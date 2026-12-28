//! Чтение `.DS_Store` из корзины macOS: Finder записывает туда, откуда удалён каждый файл.
//! Формат не описан Apple, поэтому любая неожиданность означает «неизвестно», а не ошибку.
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

/// Папка относительно корня тома и прежнее имя.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Origin {
    pub dir: String,
    pub name: Option<String>,
}

/// Буквы «й» и «ё» macOS хранит то одним знаком, то двумя.
pub fn key(name: &str) -> String {
    name.nfc().collect()
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn text(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let v: Vec<u16> = self.take(n.checked_mul(2)?)?.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
        String::from_utf16(&v).ok()
    }
}

struct Store<'a> {
    /// Без первых четырёх байт: все смещения считаются отсюда.
    data: &'a [u8],
    blocks: Vec<u32>,
    out: HashMap<String, Origin>,
    /// Испорченный файл может ссылаться сам на себя.
    left: usize,
}

impl<'a> Store<'a> {
    fn block(&self, n: u32) -> Option<Reader<'a>> {
        let a = *self.blocks.get(n as usize)?;
        let from = (a & !0x1f) as usize;
        let b = self.data.get(from..from.checked_add(1usize.checked_shl(a & 0x1f)?)?)?;
        Some(Reader { b, at: 0 })
    }

    fn node(&mut self, n: u32) -> Option<()> {
        self.left = self.left.checked_sub(1)?;
        let mut r = self.block(n)?;
        let (last, count) = (r.u32()?, r.u32()?);
        for _ in 0..count {
            if last != 0 {
                let child = r.u32()?;
                self.node(child)?;
            }
            self.record(&mut r)?;
        }
        if last != 0 {
            self.node(last)?;
        }
        Some(())
    }

    fn record(&mut self, r: &mut Reader) -> Option<()> {
        let name = r.text()?;
        let what = r.take(4)?;
        match r.take(4)? {
            b"ustr" => {
                let s = r.text()?;
                if what == b"ptbL" {
                    self.out.entry(key(&name)).or_default().dir = s;
                } else if what == b"ptbN" {
                    self.out.entry(key(&name)).or_default().name = Some(s);
                }
            }
            b"bool" => drop(r.take(1)?),
            b"long" | b"shor" | b"type" => drop(r.take(4)?),
            b"comp" | b"dutc" => drop(r.take(8)?),
            b"blob" => {
                let n = r.u32()? as usize;
                r.take(n)?;
            }
            _ => return None,
        }
        Some(())
    }
}

/// Прежние места по именам в корзине. Из повреждённого файла — то, что успели прочитать.
pub fn origins(file: &[u8]) -> HashMap<String, Origin> {
    let mut s = Store { data: file.get(4..).unwrap_or_default(), blocks: vec![], out: HashMap::new(), left: 100_000 };
    let _ = read(&mut s);
    s.out.retain(|_, o| !o.dir.is_empty());
    s.out
}

fn read(s: &mut Store) -> Option<()> {
    let mut r = Reader { b: s.data, at: 0 };
    if r.take(4)? != b"Bud1" {
        return None;
    }
    let mut r = Reader { b: s.data, at: r.u32()? as usize };
    let count = r.u32()? as usize;
    r.u32()?;
    let table = r.take(count.div_ceil(256).checked_mul(1024)?)?;
    s.blocks = table.as_chunks::<4>().0.iter().take(count).map(|c| u32::from_be_bytes(*c)).collect();
    for _ in 0..r.u32()? {
        let n = r.take(1)?[0] as usize;
        let name = r.take(n)?;
        let block = r.u32()?;
        if name == b"DSDB" {
            let root = s.block(block)?.u32()?;
            return s.node(root);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл создан библиотекой ds_store для Python, а не нашим кодом.
    const SAMPLE: &[u8] = include_bytes!("../tests/data/trash.dsstore");

    #[test]
    fn reads_origins() {
        let v = origins(SAMPLE);
        assert_eq!(v.len(), 72);
        let get = |n: &str| v[&key(n)].clone();
        for i in 0..70 {
            let name = format!("файл {i:03}.txt");
            assert_eq!(get(&name), Origin { dir: format!("Users/me/Папка {i}/"), name: Some(name) });
        }
        assert_eq!(get("отчёт 12.30.45.txt").name.unwrap(), "отчёт.txt");
        assert_eq!(get("мой ёж.txt").dir, "System/Volumes/Data/Users/me/Desktop/");
    }

    #[test]
    fn survives_damage() {
        for n in (0..SAMPLE.len()).step_by(61) {
            origins(&SAMPLE[..n]);
            let mut b = SAMPLE.to_vec();
            for x in b.iter_mut().skip(n).take(3) {
                *x = 0xff;
            }
            origins(&b);
        }
        assert!(origins(b"").is_empty() && origins(&[0; 9000]).is_empty());
    }
}
