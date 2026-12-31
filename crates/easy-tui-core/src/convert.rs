//! Преобразование видео, фото и звука. Видео и звук делает ffmpeg, фото — сама программа,
//! а форматы, которых она не читает (HEIC, AVIF), сначала открывает подходящая утилита.
use crate::archive::suspend;
use crate::fsops::{finish, Ctx, CANCELLED};
use crate::naming::{reserve, unique_path};
use crate::{proc, tr, trf, CancellationToken};
use anyhow::{anyhow, bail, Context, Result};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Video,
    Photo,
    Sound,
}

pub fn media(p: &Path) -> Option<Media> {
    Some(match p.extension()?.to_str()?.to_lowercase().as_str() {
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp" | "mts" | "m2ts" => Media::Video,
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif" => Media::Photo,
        "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "wma" | "aiff" | "aif" => Media::Sound,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// Видео поменьше, MP4.
    Shrink,
    Mp3,
    /// Дорожка как есть, без потерь.
    Track,
    Jpg,
    Png,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub goal: Goal,
    /// 0 — получше, 1 — хорошее, 2 — поменьше.
    pub quality: usize,
    /// Предел: у видео короткая сторона, у фото длинная; 0 — как есть.
    pub size: u32,
    /// Видео: оставить звук. Фото: оставить дату и место съёмки.
    pub keep: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub size: u64,
    pub secs: f64,
    pub width: u32,
    pub height: u32,
    pub sound: Option<String>,
    /// Бит в секунду у звука.
    pub sound_rate: u64,
}

fn ffmpeg(name: &str) -> Result<PathBuf> {
    proc::which(name).with_context(|| trf!("нужен {name}: установите пакет ffmpeg", "{name} is required: install the ffmpeg package"))
}

/// Что внутри файла.
pub fn probe(p: &Path, cancel: &CancellationToken) -> Result<Info> {
    let size = fs::metadata(p).with_context(|| p.display().to_string())?.len();
    if media(p) == Some(Media::Photo) {
        // размер в точках узнать у HEIC без утилит нельзя, и это не беда
        let (width, height) = image::image_dimensions(p).unwrap_or_default();
        return Ok(Info { size, width, height, ..Default::default() });
    }
    let mut c = Command::new(ffmpeg("ffprobe")?);
    c.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(p);
    let out = proc::output(&mut c, cancel, Duration::from_secs(30), 4 << 20).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut { anyhow!("{}: {e}", name(p)) } else { anyhow!("{}", trf!("{}: файл повреждён или это не видео и не звук", "{}: the file is damaged or is not video or audio", name(p))) }
    })?;
    Ok(Info { size, ..parse(&serde_json::from_slice(&out)?) })
}

fn parse(j: &serde_json::Value) -> Info {
    let num = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let mut i = Info { secs: num(&j["format"]["duration"]), ..Default::default() };
    for s in j["streams"].as_array().into_iter().flatten() {
        match s["codec_type"].as_str() {
            // обложка альбома — тоже «видео»
            Some("video") if i.width == 0 && s["disposition"]["attached_pic"] != 1 => {
                (i.width, i.height) = (s["width"].as_u64().unwrap_or(0) as u32, s["height"].as_u64().unwrap_or(0) as u32);
            }
            Some("audio") if i.sound.is_none() => {
                i.sound = s["codec_name"].as_str().map(Into::into);
                i.sound_rate = num(&s["bit_rate"]) as u64;
            }
            _ => {}
        }
    }
    i
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Расширение, в котором дорожка ляжет без пересжатия.
fn track_ext(codec: &str) -> &'static str {
    match codec {
        "aac" | "alac" => "m4a",
        "mp3" => "mp3",
        "opus" => "opus",
        "vorbis" => "ogg",
        "flac" => "flac",
        "ac3" => "ac3",
        "eac3" => "eac3",
        c if c.starts_with("pcm_") => "wav",
        _ => "mka",
    }
}

/// Папка и имя результата. Несколько фото складываются в отдельную папку, остальное ложится рядом.
pub fn target(p: &Path, many: bool, o: &Options, i: &Info) -> (PathBuf, String) {
    let dir = p.parent().unwrap_or(Path::new("")).to_path_buf();
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    match o.goal {
        Goal::Shrink if o.size > 0 => (dir, format!("{stem}_{}p.mp4", o.size)),
        Goal::Shrink => (dir, format!("{stem}_{}.mp4", tr!("сжато", "small"))),
        Goal::Mp3 => (dir, format!("{stem}.mp3")),
        Goal::Track => (dir, format!("{stem}.{}", track_ext(i.sound.as_deref().unwrap_or("")))),
        Goal::Jpg | Goal::Png => {
            let (up, ext) = if o.goal == Goal::Jpg { ("JPG", "jpg") } else { ("PNG", "png") };
            (if many { dir.join(up) } else { dir }, format!("{stem}.{ext}"))
        }
    }
}

const MP3: [u64; 3] = [256, 192, 128];

/// Ключи ffmpeg между входом и выходом.
fn encoding(o: &Options, i: &Info) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match o.goal {
        Goal::Shrink => {
            let mut v = s(&["-map", "0:v:0", "-c:v", "libx264", "-preset", "medium", "-pix_fmt", "yuv420p", "-crf"]);
            v.push(["19", "23", "28"][o.quality.min(2)].into());
            // ffmpeg сам поворачивает кадр, поэтому какая сторона короткая, решает фильтр; стороны должны быть чётными
            let n = o.size;
            v.extend(s(&["-vf"]));
            v.push(match n {
                0 => "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
                n => format!("scale=w='if(gt(iw,ih),-2,min({n},trunc(iw/2)*2))':h='if(gt(iw,ih),min({n},trunc(ih/2)*2),-2)'"),
            });
            if o.keep {
                v.extend(s(&["-map", "0:a:0?"]));
                // готовый AAC и MP3 не пересжимаем
                let copy = matches!(i.sound.as_deref(), Some("aac" | "mp3"));
                v.extend(if copy { s(&["-c:a", "copy"]) } else { s(&["-c:a", "aac", "-b:a", "160k"]) });
            } else {
                v.push("-an".into());
            }
            v
        }
        Goal::Mp3 => {
            let mut v = s(&["-map", "0:a:0", "-c:a", "libmp3lame", "-b:a"]);
            v.push(format!("{}k", MP3[o.quality.min(2)]));
            v
        }
        Goal::Track => s(&["-map", "0:a:0", "-c:a", "copy"]),
        Goal::Jpg | Goal::Png => vec![],
    }
}

/// Примерный размер результата.
pub fn estimate(files: &[(PathBuf, Info)], o: &Options, cancel: &CancellationToken) -> Result<u64> {
    let secs: f64 = files.iter().map(|f| f.1.secs).sum();
    match o.goal {
        Goal::Mp3 => Ok((secs * MP3[o.quality.min(2)] as f64 * 125.0) as u64),
        Goal::Track => Ok(files.iter().map(|(_, i)| (i.secs * i.sound_rate as f64 / 8.0) as u64).sum()),
        Goal::Shrink => {
            // сжимаем три коротких отрывка самого большого файла и переносим результат на всё
            let (p, i) = files.iter().max_by_key(|f| f.1.size).context("empty")?;
            let bin = ffmpeg("ffmpeg")?;
            let part = 2.0f64.min(i.secs / 3.0).max(0.1);
            let mut bytes = 0;
            for at in [0.15, 0.5, 0.8] {
                let mut c = Command::new(&bin);
                c.args(["-nostdin", "-v", "error", "-ss", &format!("{:.2}", i.secs * at), "-t", &format!("{part:.2}"), "-i"]).arg(p);
                c.args(encoding(o, i)).args(["-f", "matroska", "-"]);
                bytes += proc::output(&mut c, cancel, Duration::from_secs(60), 512 << 20)?.len();
            }
            Ok((bytes as f64 / (3.0 * part) * secs) as u64)
        }
        Goal::Jpg | Goal::Png => {
            let (mut was, mut now) = (0, 0);
            for (p, i) in files.iter().step_by(files.len().div_ceil(3).max(1)) {
                now += picture(p, o, cancel)?.len() as u64;
                was += i.size;
            }
            let all: u64 = files.iter().map(|f| f.1.size).sum();
            Ok((all as f64 * now as f64 / was.max(1) as f64) as u64)
        }
    }
}

struct Shot {
    img: DynamicImage,
    icc: Option<Vec<u8>>,
}

fn decode(r: impl BufRead + Seek) -> Result<Shot> {
    let mut d = ImageReader::new(r).with_guessed_format()?.into_decoder()?;
    let turn = d.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = d.icc_profile().unwrap_or_default();
    let mut img = DynamicImage::from_decoder(d)?;
    img.apply_orientation(turn);
    Ok(Shot { img, icc })
}

/// Снимок в формате, которого программа сама не читает.
fn decode_with_tool(p: &Path, cancel: &CancellationToken) -> Result<Shot> {
    let wait = Duration::from_secs(120);
    // sips есть на каждом маке, но пишет только в файл
    if let Some(bin) = proc::which("sips").filter(|_| cfg!(target_os = "macos")) {
        let tmp = unique_path(&std::env::temp_dir(), OsStr::new(&format!("easy-tui-{}.jpg", std::process::id())), false);
        let r = proc::output(Command::new(bin).args(["-s", "format", "jpeg", "-s", "formatOptions", "100"]).arg(p).arg("--out").arg(&tmp), cancel, wait, 1 << 20)
            .map_err(anyhow::Error::from)
            .and_then(|_| decode(BufReader::new(fs::File::open(&tmp)?)));
        let _ = fs::remove_file(&tmp);
        if r.is_ok() || cancel.is_cancelled() {
            return r;
        }
    }
    let tools: [(&str, &[&str], &[&str]); 2] = [
        ("magick", &[], &["-auto-orient", "png:-"]),
        ("ffmpeg", &["-nostdin", "-v", "error", "-i"], &["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]),
    ];
    for (tool, before, after) in tools {
        let Some(bin) = proc::which(tool) else { continue };
        let got = proc::output(Command::new(bin).args(before).arg(p).args(after), cancel, wait, 512 << 20);
        if cancel.is_cancelled() {
            bail!(CANCELLED);
        }
        let Some(shot) = got.ok().and_then(|b| decode(Cursor::new(b)).ok()) else { continue };
        // старый ffmpeg достаёт из снимка iPhone только один из квадратов, на которые тот нарезан
        let small = exif_of(p).is_some_and(|e| {
            let side = |t| e.get_field(t, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0));
            matches!((side(exif::Tag::PixelXDimension), side(exif::Tag::PixelYDimension)),
                (Some(w), Some(h)) if w.max(h) > 2 * shot.img.width().max(shot.img.height()))
        });
        if !small {
            return Ok(shot);
        }
    }
    bail!("{}", tr!("этот снимок открыть нечем: установите ImageMagick или свежий ffmpeg", "nothing here can open this photo: install ImageMagick or a recent ffmpeg"))
}

fn exif_of(p: &Path) -> Option<exif::Exif> {
    exif::Reader::new().read_from_container(&mut BufReader::new(fs::File::open(p).ok()?)).ok()
}

/// Готовый файл картинки.
fn picture(p: &Path, o: &Options, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let shot = if matches!(ext.as_str(), "heic" | "heif" | "avif") {
        decode_with_tool(p, cancel)
    } else {
        decode(BufReader::new(fs::File::open(p)?))
    };
    let Shot { mut img, icc } = shot.with_context(|| name(p))?;
    if o.size > 0 && img.width().max(img.height()) > o.size {
        img = img.resize(o.size, o.size, image::imageops::FilterType::Lanczos3);
    }
    let meta = exif_of(p).filter(|_| o.keep).map(|e| {
        let mut b = e.buf().to_vec();
        // картинка уже повёрнута как надо
        let _ = Orientation::remove_from_exif_chunk(&mut b);
        b
    });
    let mut out = Cursor::new(vec![]);
    fn write(mut e: impl ImageEncoder, img: DynamicImage, icc: Option<Vec<u8>>, meta: Option<Vec<u8>>) -> Result<()> {
        if let Some(i) = icc {
            let _ = e.set_icc_profile(i);
        }
        // в JPEG сведения больше 64 КБ не помещаются
        if let Some(m) = meta.filter(|m| m.len() < 65_000) {
            let _ = e.set_exif_metadata(m);
        }
        img.write_with_encoder(e)?;
        Ok(())
    }
    if o.goal == Goal::Png {
        write(image::codecs::png::PngEncoder::new(&mut out), img, icc, meta)?;
    } else {
        // прозрачного в JPEG не бывает: под ним будет белое
        let img = if img.color().has_alpha() {
            let mut back = image::RgbaImage::from_pixel(img.width(), img.height(), image::Rgba([255; 4]));
            image::imageops::overlay(&mut back, &img.to_rgba8(), 0, 0);
            DynamicImage::ImageRgba8(back).to_rgb8()
        } else {
            img.to_rgb8()
        };
        let e = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, [95, 88, 75][o.quality.min(2)]);
        write(e, DynamicImage::ImageRgb8(img), icc, meta)?;
    }
    Ok(out.into_inner())
}

/// Запускает ffmpeg, показывая, сколько миллисекунд записи уже готово.
fn encode(p: &Path, tmp: &Path, o: &Options, i: &Info, before: u64, ctx: &Ctx) -> Result<()> {
    let mut c = Command::new(ffmpeg("ffmpeg")?);
    c.args(["-nostdin", "-y", "-v", "error", "-progress", "pipe:1", "-nostats", "-i"]).arg(p);
    c.args(encoding(o, i)).args(["-map_metadata", "0"]);
    if o.goal == Goal::Shrink {
        c.args(["-movflags", "+faststart"]);
    }
    let mut k = c.arg(tmp).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (out, mut err) = (k.stdout.take().expect("pipe"), k.stderr.take().expect("pipe"));
    std::thread::scope(|s| {
        s.spawn(|| {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(us) = l.strip_prefix("out_time_us=").and_then(|x| x.trim().parse::<u64>().ok()) {
                    ctx.progress.done.fetch_max(before + (us / 1000).min((i.secs * 1000.0) as u64), Relaxed);
                }
            }
        });
        let said = s.spawn(move || {
            let mut b = vec![];
            let _ = err.by_ref().take(64 << 10).read_to_end(&mut b);
            // остальное дочитываем, чтобы ffmpeg не встал на полной трубе
            let _ = std::io::copy(&mut err, &mut std::io::sink());
            String::from_utf8_lossy(&b).into_owned()
        });
        let mut asleep = false;
        let status = loop {
            if ctx.cancel.is_cancelled() {
                let _ = k.kill();
                let _ = k.wait();
                bail!(CANCELLED);
            }
            if ctx.progress.flow.paused() != asleep {
                asleep = !asleep;
                suspend(&k, asleep);
            }
            if let Some(s) = k.try_wait()? {
                break s;
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        if status.success() {
            return Ok(());
        }
        let t = said.join().unwrap_or_default();
        if t.contains("Unknown encoder") {
            bail!("{}", tr!("в этом ffmpeg нет нужного кодировщика (x264 или LAME): поставьте полную сборку", "this ffmpeg lacks the required encoder (x264 or LAME): install the full build"));
        }
        let v: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
        bail!("{}", if v.is_empty() { status.to_string() } else { v[v.len().saturating_sub(3)..].join("\n") })
    })
}

/// Преобразует файлы. Оригиналы остаются, результат появляется под своим именем только готовым.
pub fn run(files: &[PathBuf], o: &Options, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let photo = matches!(o.goal, Goal::Jpg | Goal::Png);
    let (mut out, mut errs, mut todo) = (vec![], vec![], vec![]);
    for p in files {
        ctx.check()?;
        match probe(p, ctx.cancel) {
            Ok(i) if !photo && o.goal != Goal::Shrink && i.sound.is_none() => errs.push(trf!("{}: здесь нет звука", "{}: there is no sound here", name(p))),
            Ok(i) => todo.push((p, i)),
            Err(e) => errs.push(format!("{e:#}")),
        }
    }
    let weight = |i: &Info| if photo { 1 } else { ((i.secs * 1000.0) as u64).max(1) };
    ctx.progress.total.store(todo.iter().map(|t| weight(&t.1)).sum(), Relaxed);
    let mut before = 0;
    for (p, i) in &todo {
        ctx.check()?;
        *ctx.progress.current.lock().unwrap() = name(p);
        let (dir, want) = target(p, files.len() > 1, o, i);
        let one = || -> Result<PathBuf> {
            fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
            let tmp = unique_path(&dir, OsStr::new(&format!(".easy-tui-{}-{want}", std::process::id())), false);
            let made = if photo {
                picture(p, o, ctx.cancel).and_then(|b| Ok(fs::write(&tmp, b)?))
            } else {
                encode(p, &tmp, o, i, before, ctx)
            };
            let r = made.and_then(|_| {
                // дата файла — как у оригинала, чтобы сортировка по дате не сбилась
                if let Ok(t) = fs::metadata(p).and_then(|m| m.modified()) {
                    let _ = fs::OpenOptions::new().write(true).open(&tmp).and_then(|f| f.set_modified(t));
                }
                let to = reserve(&dir, &OsString::from(&want), false)?;
                fs::rename(&tmp, &to).with_context(|| to.display().to_string())?;
                Ok(to)
            });
            if r.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            r
        };
        match one() {
            Ok(to) => out.push(to),
            Err(_) if ctx.cancel.is_cancelled() => bail!(CANCELLED),
            Err(e) => {
                let e = format!("{e:#}");
                errs.push(if e.starts_with(&name(p)) { e } else { format!("{}: {e}", name(p)) });
            }
        }
        before += weight(i);
        ctx.progress.done.store(before, Relaxed);
    }
    finish(errs)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsops::Progress;
    use std::sync::Mutex;

    fn opt(goal: Goal) -> Options {
        Options { goal, quality: 1, size: 0, keep: true }
    }

    /// EXIF с поворотом и датой съёмки.
    fn exif_bytes(turn: u8) -> Vec<u8> {
        let mut t = b"II*\0\x08\0\0\0\x02\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        t.extend([turn, 0, 0, 0]);
        t.extend(b"\x32\x01\x02\0\x14\0\0\0\x26\0\0\0\0\0\0\0");
        t.extend(b"2024:03:09 10:00:00\0");
        t
    }

    #[test]
    fn photos_keep_date_and_turn() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        // верхняя половина красная; поворот 6 — камеру держали боком
        let img = image::RgbImage::from_fn(80, 40, |_, y| if y < 20 { image::Rgb([250, 0, 0]) } else { image::Rgb([0, 0, 250]) });
        let mut e = image::codecs::jpeg::JpegEncoder::new_with_quality(fs::File::create(d.join("a.jpg")).unwrap(), 95);
        e.set_exif_metadata(exif_bytes(6)).unwrap();
        img.write_with_encoder(e).unwrap();
        image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 0, 0])).save(d.join("b.png")).unwrap();
        fs::write(d.join("c.png"), "не картинка").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::OpenOptions::new().write(true).open(d.join("a.jpg")).unwrap().set_modified(old).unwrap();

        let (c, progress, undo) = (CancellationToken::new(), Progress::default(), Mutex::new(vec![]));
        let ctx = Ctx { cancel: &c, progress: &progress, verify_content: false, undo: &undo, plan: None, trail: None };
        let e = run(&["a.jpg", "b.png", "c.png"].map(|n| d.join(n)), &Options { size: 40, ..opt(Goal::Jpg) }, &ctx).unwrap_err();
        assert!(e.to_string().starts_with("c.png") && !e.to_string().contains('\n'), "{e}");
        let a = image::open(d.join("JPG/a.jpg")).unwrap().to_rgb8();
        assert_eq!(a.dimensions(), (20, 40), "повёрнуто и уменьшено");
        assert!(a.get_pixel(17, 20)[0] > 200 && a.get_pixel(2, 20)[2] > 200, "верх кадра оказался справа");
        let x = exif_of(&d.join("JPG/a.jpg")).unwrap();
        assert_eq!(x.get_field(exif::Tag::Orientation, exif::In::PRIMARY).unwrap().value.get_uint(0), Some(1));
        assert!(x.get_field(exif::Tag::DateTime, exif::In::PRIMARY).is_some());
        assert_eq!(fs::metadata(d.join("JPG/a.jpg")).unwrap().modified().unwrap(), old);
        assert!(image::open(d.join("JPG/b.jpg")).unwrap().to_rgb8().get_pixel(5, 5)[0] > 250, "прозрачное стало белым");
        assert_eq!(fs::read_dir(d.join("JPG")).unwrap().count(), 2, "временных файлов не осталось");

        // одно фото ложится рядом и чужое имя не занимает
        let v = run(&[d.join("a.jpg")], &Options { keep: false, ..opt(Goal::Jpg) }, &ctx).unwrap();
        assert_eq!(v, [d.join("a_1.jpg")]);
        assert!(exif_of(&v[0]).is_none(), "дата и место убраны");
        let files: Vec<_> = ["a.jpg", "b.png"].map(|n| (d.join(n), probe(&d.join(n), &c).unwrap())).into();
        assert!(estimate(&files, &opt(Goal::Png), &c).unwrap() > 0);
    }

    #[test]
    fn reads_probe_and_names_results() {
        let j = serde_json::json!({"format": {"duration": "200.5"}, "streams": [
            {"codec_type": "video", "width": 600, "height": 600, "disposition": {"attached_pic": 1}},
            {"codec_type": "video", "width": 3840, "height": 2160, "disposition": {"attached_pic": 0}},
            {"codec_type": "audio", "codec_name": "aac", "bit_rate": "128000"}, {"codec_type": "audio", "codec_name": "ac3"}]});
        let i = parse(&j);
        assert_eq!(i, Info { size: 0, secs: 200.5, width: 3840, height: 2160, sound: Some("aac".into()), sound_rate: 128_000 });
        let f = |g, size, many| target(Path::new("/в/отпуск.mov"), many, &Options { size, ..opt(g) }, &i);
        assert_eq!(f(Goal::Shrink, 1080, true), ("/в".into(), "отпуск_1080p.mp4".into()));
        assert_eq!(f(Goal::Track, 0, false).1, "отпуск.m4a");
        assert_eq!(f(Goal::Png, 0, true).0, Path::new("/в/PNG"));
        let files = [(PathBuf::from("x"), i)];
        let c = CancellationToken::new();
        assert_eq!(estimate(&files, &opt(Goal::Mp3), &c).unwrap(), 4_812_000);
        assert_eq!(estimate(&files, &opt(Goal::Track), &c).unwrap(), 3_208_000);
    }
}
