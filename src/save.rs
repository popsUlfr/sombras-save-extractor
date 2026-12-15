//! Parser for Sombras: negative frames photo saves (GVAS / UE5).
//!
//! The save holds a `PhotosTaken : ArrayProperty` of `SombrasPhotoData` structs;
//! each entry has a full JPEG (`CompressedImageData`), a thumbnail, an optional
//! secondary variant, display text (FText: inline / empty / string-table key),
//! a few bool flags and an inspiration-point count. See project notes for the
//! byte-level grammar.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context as _, Result};

pub struct Photo {
    pub name: String,
    pub category: String,
    pub sight: String,
    pub favourite: bool,
    pub ghost: bool,
    pub developed: bool,
    pub not_real: bool,
    pub points: i32,
    pub image: Vec<u8>,
    pub thumb: Vec<u8>,
    pub secondary: Option<Vec<u8>>,
    /// paths of the JPEGs written to the thumbnail/cache dir (used for drag & drop)
    pub image_path: PathBuf,
    pub thumb_path: PathBuf,
}

struct Reader<'a> {
    d: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8> {
        let v = self.d.get(self.pos).copied().ok_or_else(|| self.eof())?;
        self.pos += 1;
        Ok(v)
    }

    fn i32(&mut self) -> Result<i32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(i32::from_le_bytes(b))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self
            .d
            .get(self.pos..self.pos + n)
            .ok_or_else(|| self.eof())?;
        self.pos += n;
        Ok(s)
    }

    fn eof(&self) -> anyhow::Error {
        anyhow!("unexpected end of file at {}", self.pos)
    }

    /// FString with signed length: >0 ANSI bytes (incl NUL), <0 UTF-16 code units.
    fn fstr(&mut self) -> Result<String> {
        let n = self.i32()?;
        if n == 0 {
            return Ok(String::new());
        }
        if !(-65536..=65536).contains(&n) {
            bail!("bad string length {n} at {}", self.pos - 4);
        }
        if n > 0 {
            let s = self.take(n as usize)?;
            if s.last() != Some(&0) {
                bail!("string not NUL-terminated at {} (len {})", self.pos, n);
            }
            Ok(String::from_utf8_lossy(&s[..s.len() - 1]).into_owned())
        } else {
            let units = (-n) as usize;
            let mut s = self.take(units * 2)?;
            if s.ends_with(b"\0\0") {
                s = &s[..s.len() - 2];
            }
            Ok(utf16_to_string(s))
        }
    }

    /// A property tag name, if one plausibly starts here: (int len, printable, NUL).
    fn tag_at(d: &[u8], pos: usize) -> Option<(usize, String)> {
        let n = i32::from_le_bytes(d.get(pos..pos + 4)?.try_into().ok()?) as usize;
        if n == 0 || n > 64 {
            return None;
        }
        let s = d.get(pos + 4..pos + 4 + n)?;
        if s.last() != Some(&0)
            || !s[..n - 1]
                .iter()
                .all(|c| c.is_ascii_graphic() || *c == b' ')
        {
            return None;
        }
        Some((4 + n, String::from_utf8_lossy(&s[..n - 1]).into_owned()))
    }
}

fn utf16_to_string(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// FText body after the [int32 A=0][int32 B][byte C] envelope; B bytes total.
fn parse_ftext(r: &mut Reader, b: i32) -> Result<String> {
    if b == 0 {
        return Ok(String::new());
    }
    let start = r.pos;
    let _end = start + b as usize;
    let flags = r.i32()?;
    let x = r.i32()?;
    let _z = r.u8()?;
    match (flags, x) {
        (0, 255) => Ok(String::new()), // empty
        (2, _) => r.fstr(),            // inline source string
        (0, 256) => {
            // string-table reference: byte + table id + key
            let _ = r.u8()?;
            let _table = r.fstr()?;
            let key = r.fstr()?;
            Ok(key)
        }
        _ => bail!("unsupported FText variant ({flags}, {x}) at {start}"),
    }
}

/// SoftObjectProperty: `b` bytes of fstr fields after the envelope, plus an
/// optional trailing fstr (subobject path) that extends beyond `b` — consume
/// it only when the next tag is a known property name.
fn parse_soft_object_fields(r: &mut Reader, b: i32) -> Result<Vec<String>> {
    if b < 0 || b > 4096 {
        bail!("bad soft-object size {b}");
    }
    let mut fields = Vec::new();
    let end = r.pos + b as usize;
    while r.pos < end {
        let n = r.i32()?;
        if n < 0 || n > 4096 || r.pos + n as usize > end {
            bail!("soft-object bad field len {n} @ {}", r.pos - 4);
        }
        let s = r.take(n as usize)?;
        fields.push(cstring(s));
    }
    let m = r.pos;
    if r.pos + 4 <= r.d.len() {
        let t = i32::from_le_bytes(r.d[r.pos..r.pos + 4].try_into().unwrap());
        if t > 0 && t <= 4096 && r.pos + 4 + t as usize <= r.d.len() {
            let s = &r.d[r.pos + 4..r.pos + 4 + t as usize];
            let ok = s.last() == Some(&0)
                && s[..t as usize - 1]
                    .iter()
                    .all(|c| c.is_ascii_graphic() || *c == b' ');
            if ok {
                let next = Reader::tag_at(r.d, m + 4 + t as usize).map(|(_, n)| n);
                if matches!(
                    next.as_deref(),
                    Some("None")
                        | Some("CompressedImageData")
                        | Some("ThumbnailImageData")
                        | Some("ThumbnailTexture")
                        | Some("IsFavourite")
                        | Some("IsGhost")
                        | Some("IsDeveloped")
                        | Some("PhotoName")
                        | Some("PhotoCategory")
                        | Some("InspirationPoints")
                        | Some("Texture")
                        | Some("IsNotReal")
                        | Some("SecundaryCompressedImageData")
                        | Some("SecundaryTexture")
                        | Some("SightPhotographed")
                ) {
                    fields.push(cstring(&r.d[m + 4..m + 4 + t as usize]));
                    r.pos = m + 4 + t as usize;
                    return Ok(fields);
                }
            }
        }
        r.pos = m;
    }
    Ok(fields)
}

fn cstring(s: &[u8]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).into_owned()
}

/// Human-readable sight identifier from a SightPhotographed soft object:
/// the photo-actor instance path, empty when the photo has no sight.
fn soft_sight_name(fields: &[String]) -> String {
    if fields.first().map(String::as_str) != Some("None") {
        if let Some(sub) = fields.get(2) {
            if !sub.is_empty() && sub != "None" {
                return sub.clone();
            }
        }
    }
    String::new()
}

fn parse_byte_array(r: &mut Reader) -> Result<Vec<u8>> {
    let inner = {
        let _one = r.i32()?;
        r.fstr()?
    };
    if inner != "ByteProperty" {
        bail!("unexpected array element type {inner}");
    }
    let _a = r.i32()?;
    let size = r.i32()?;
    let _c = r.u8()?;
    if size < 4 {
        bail!("bad byte array size {size}");
    }
    let count = r.i32()?;
    if count < 0 || count as i64 + 4 != size as i64 {
        let ctx = r.d[(r.pos - 16)..(r.pos + 16)]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        bail!(
            "byte array size {size} but count {count} @{} ctx: {ctx}",
            r.pos - 13
        );
    }
    Ok(r.take(count as usize)?.to_vec())
}

struct Partial {
    name: String,
    category: String,
    sight: String,
    favourite: bool,
    ghost: bool,
    developed: bool,
    not_real: bool,
    points: i32,
    image: Vec<u8>,
    thumb: Vec<u8>,
    secondary: Option<Vec<u8>>,
}

impl Partial {
    fn new() -> Self {
        Partial {
            name: String::new(),
            category: String::new(),
            sight: String::new(),
            favourite: false,
            ghost: false,
            developed: false,
            not_real: false,
            points: 0,
            image: Vec::new(),
            thumb: Vec::new(),
            secondary: None,
        }
    }

    fn finish(self, photos: &mut Vec<Photo>) {
        photos.push(Photo {
            name: self.name,
            category: self.category,
            sight: self.sight,
            favourite: self.favourite,
            ghost: self.ghost,
            developed: self.developed,
            not_real: self.not_real,
            points: self.points,
            image: self.image,
            thumb: self.thumb,
            secondary: self.secondary,
            image_path: PathBuf::new(),
            thumb_path: PathBuf::new(),
        });
    }
}

pub fn parse(data: &[u8]) -> Result<Vec<Photo>> {
    // GVAS header is a fixed blob; the savegame class FString starts at 0x746.
    let mut r = Reader {
        d: data,
        pos: 0x746,
    };
    let class = r.fstr()?;
    if !class.starts_with("/Script/") {
        bail!("bad class name at 0x746: {class:?} — not a GVAS save?");
    }
    if !class.contains("Photos") {
        bail!("this is a {class} save, not the photo album");
    }
    if r.u8()? != 0 {
        bail!("expected 0x00 after class name");
    }

    let mut photos: Vec<Photo> = Vec::new();
    let mut cur: Option<Partial> = None;
    loop {
        let Some((_tag_len, name)) = Reader::tag_at(data, r.pos) else {
            break;
        };
        r.pos += _tag_len; // past name; fstr reads type
        if name == "None" {
            break;
        }
        let ty = r.fstr()?;
        match (name.as_str(), ty.as_str()) {
            ("PhotosTaken", "ArrayProperty") => {
                // [1][StructProperty][1][SombrasPhotoData][1][/Script/Sombras]
                // [int32 0][byte][int32 size][int32 count]
                let _one = r.i32()?;
                let _inner = r.fstr()?;
                let _one = r.i32()?;
                let _struct_name = r.fstr()?;
                let _one = r.i32()?;
                let _script = r.fstr()?;
                let _z = r.i32()?;
                let _cb = r.u8()?;
                let _sz = r.i32()?;
                let _count = r.i32()?;
            }
            ("CompressedImageData", _) => {
                if let Some(p) = cur.take() {
                    p.finish(&mut photos);
                }
                cur = Some(Partial::new());
                cur.as_mut().unwrap().image = parse_byte_array(&mut r)?;
            }
            ("ThumbnailImageData", _) => {
                cur.as_mut()
                    .ok_or_else(|| anyhow!("thumbnail before first photo"))?
                    .thumb = parse_byte_array(&mut r)?;
            }
            ("SecundaryCompressedImageData", _) => {
                let data = parse_byte_array(&mut r)?;
                cur.as_mut()
                    .ok_or_else(|| anyhow!("secondary image before first photo"))?
                    .secondary = (!data.is_empty()).then_some(data);
            }
            ("PhotoName" | "PhotoCategory" | "SightPhotographed", "TextProperty") => {
                let _a = r.i32()?;
                let b = r.i32()?;
                let _c = r.u8()?;
                let text = parse_ftext(&mut r, b)?;
                let p = cur
                    .as_mut()
                    .ok_or_else(|| anyhow!("text before first photo"))?;
                match name.as_str() {
                    "PhotoName" => p.name = text,
                    "PhotoCategory" => p.category = text,
                    _ => p.sight = text,
                }
            }
            ("SightPhotographed", "SoftObjectProperty") => {
                let _a = r.i32()?;
                let b = r.i32()?;
                let _c = r.u8()?;
                let fields = parse_soft_object_fields(&mut r, b)?;
                cur.as_mut()
                    .ok_or_else(|| anyhow!("softobj before first photo"))?
                    .sight = soft_sight_name(&fields);
            }
            ("InspirationPoints", _) => {
                let _a = r.i32()?;
                let b = r.i32()?;
                let _c = r.u8()?;
                if b != 4 {
                    bail!("bad int size {b}");
                }
                cur.as_mut()
                    .ok_or_else(|| anyhow!("int before first photo"))?
                    .points = r.i32()?;
            }
            ("IsFavourite", _) | ("IsGhost", _) | ("IsDeveloped", _) | ("IsNotReal", _) => {
                let _a = r.i32()?;
                let b = r.i32()?;
                let c = r.u8()?;
                if b != 0 {
                    bail!("bad bool size {b}");
                }
                let p = cur
                    .as_mut()
                    .ok_or_else(|| anyhow!("bool before first photo"))?;
                match name.as_str() {
                    "IsFavourite" => p.favourite = c != 0,
                    "IsGhost" => p.ghost = c != 0,
                    "IsDeveloped" => p.developed = c != 0,
                    _ => p.not_real = c != 0,
                }
            }
            ("ThumbnailTexture", _) | ("Texture", _) | ("SecundaryTexture", _) => {
                let _a = r.i32()?;
                let b = r.i32()?;
                let _c = r.u8()?;
                parse_soft_object_fields(&mut r, b)?;
            }
            _ => bail!("unexpected property {name}: {ty} at {}", r.pos),
        }
    }
    if let Some(p) = cur.take() {
        p.finish(&mut photos);
    }
    if photos.is_empty() {
        bail!("no photos found");
    }
    Ok(photos)
}

pub fn sanitize(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' if c.is_ascii() => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        "unnamed".into()
    } else {
        cleaned
    }
}

/// Default location of the game's SaveGames folder, per platform.
#[cfg(target_os = "linux")]
pub fn save_dir() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(Path::new(&home).join(
        ".local/share/Steam/steamapps/compatdata/4553370/pfx/drive_c/users/steamuser/AppData/Local/Sombras/Saved/SaveGames",
    ))
}

#[cfg(windows)]
pub fn save_dir() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    Some(Path::new(&appdata).join("Local/Sombras/Saved/SaveGames"))
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn save_dir() -> Option<PathBuf> {
    None
}

/// All `Slot*_Photos.sav` files in the save folder, sorted.
pub fn discover_slots() -> Vec<PathBuf> {
    let Some(dir) = save_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut slots: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| {
                    let n = n.to_string_lossy();
                    n.starts_with("Slot") && n.ends_with("_Photos.sav")
                })
                .unwrap_or(false)
        })
        .collect();
    slots.sort();
    slots
}

/// Parse `path` and write JPEGs + metadata.json to `out/<slot>/`.
/// Returns (photos, files written).
pub fn export(path: &Path, out: &Path, thumbs: bool) -> Result<(usize, usize)> {
    let data = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let photos = parse(&data)?;
    let dir = out.join(path.file_stem().unwrap_or_default());
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut recs: Vec<String> = Vec::new();
    let mut n_written = 0usize;
    for (i, p) in photos.iter().enumerate() {
        let base = format!("{i:03}_{}", sanitize(&p.name));
        let mut files: Vec<(&str, &Vec<u8>, bool)> =
            vec![(".jpg", &p.image, false), (".thumb.jpg", &p.thumb, true)];
        if let Some(sec) = &p.secondary {
            files.push(("_secondary.jpg", sec, false));
        }
        let mut fw = Vec::new();
        for (suffix, blob, is_thumb) in files {
            if is_thumb && !thumbs {
                continue;
            }
            let fname = format!("{base}{suffix}");
            fs::write(dir.join(&fname), blob).with_context(|| format!("writing {}", fname))?;
            n_written += 1;
            fw.push(format!("{}: {}", jstr(&fname), blob.len()));
        }
        recs.push(format!(
            "  {{\n    \"index\": {i},\n    \"PhotoName\": {}, \"PhotoCategory\": {}, \"SightPhotographed\": {},\n    \"InspirationPoints\": {}, \"IsFavourite\": {}, \"IsGhost\": {}, \"IsDeveloped\": {}, \"IsNotReal\": {},\n    \"files\": {{{}}}\n  }}",
            jstr(&p.name),
            jstr(&p.category),
            jstr(&p.sight),
            p.points,
            p.favourite,
            p.ghost,
            p.developed,
            p.not_real,
            fw.join(", "),
        ));
    }
    let json = format!(
        "{{\n  \"file\": {},\n  \"class\": \"/Script/Sombras.SombrasPhotosSaveGame\",\n  \"count\": {},\n  \"photos\": [\n{}\n  ]\n}}\n",
        jstr(&path.file_name().unwrap_or_default().to_string_lossy()),
        photos.len(),
        recs.join(",\n"),
    );
    fs::write(dir.join("metadata.json"), json).context("writing metadata.json")?;
    Ok((photos.len(), n_written))
}

fn jstr(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parse the file and write JPEGs to `cache_dir` (drag&drop / thumbnails).
pub fn load(path: &Path) -> Result<Vec<Photo>> {
    let data = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut photos = parse(&data)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let dir = std::env::temp_dir()
        .join(env!("CARGO_PKG_NAME"))
        .join(stem.as_ref());
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    for (i, p) in photos.iter_mut().enumerate() {
        let base = format!("{i:03}_{}", sanitize(&p.name));
        p.image_path = dir.join(format!("{base}.jpg"));
        p.thumb_path = dir.join(format!("{base}.thumb.jpg"));
        fs::write(&p.image_path, &p.image).ok();
        fs::write(&p.thumb_path, &p.thumb).ok();
        if let Some(sec) = &p.secondary {
            fs::write(dir.join(format!("{base}_secondary.jpg")), sec).ok();
        }
    }
    Ok(photos)
}
