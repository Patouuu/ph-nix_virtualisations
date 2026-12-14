//! Écriture d'images ISO 9660 + Joliet minimales (fichiers à la racine uniquement).
//!
//! Utilisé pour : l'injection ponctuelle de fichiers (lecture seule), le seed
//! cloud-init NoCloud (volume `CIDATA`) et le fichier `autounattend.xml` Windows.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Timelike, Utc};

const SECTOR: u64 = 2048;

pub enum IsoSource {
    Bytes(Vec<u8>),
    File(PathBuf),
}

pub struct IsoEntry {
    pub name: String,
    pub source: IsoSource,
}

impl IsoEntry {
    fn len(&self) -> io::Result<u64> {
        Ok(match &self.source {
            IsoSource::Bytes(b) => b.len() as u64,
            IsoSource::File(p) => std::fs::metadata(p)?.len(),
        })
    }
}

fn both16(v: u16) -> [u8; 4] {
    let l = v.to_le_bytes();
    let b = v.to_be_bytes();
    [l[0], l[1], b[0], b[1]]
}

fn both32(v: u32) -> [u8; 8] {
    let l = v.to_le_bytes();
    let b = v.to_be_bytes();
    [l[0], l[1], l[2], l[3], b[0], b[1], b[2], b[3]]
}

fn pad_ascii(s: &str, len: usize) -> Vec<u8> {
    let mut v: Vec<u8> = s.bytes().take(len).collect();
    v.resize(len, b' ');
    v
}

fn pad_ucs2(s: &str, len: usize) -> Vec<u8> {
    let mut v: Vec<u8> = Vec::with_capacity(len);
    for u in s.encode_utf16() {
        if v.len() + 2 > len {
            break;
        }
        v.extend_from_slice(&u.to_be_bytes());
    }
    while v.len() + 2 <= len {
        v.extend_from_slice(&[0x00, 0x20]);
    }
    v.resize(len, 0);
    v
}

fn dec_datetime() -> [u8; 17] {
    let n = Utc::now();
    let s = format!(
        "{:04}{:02}{:02}{:02}{:02}{:02}00",
        n.year(),
        n.month(),
        n.day(),
        n.hour(),
        n.minute(),
        n.second()
    );
    let mut out = [0u8; 17];
    out[..16].copy_from_slice(s.as_bytes());
    out
}

fn dir_datetime() -> [u8; 7] {
    let n = Utc::now();
    [(n.year() - 1900) as u8, n.month() as u8, n.day() as u8, n.hour() as u8, n.minute() as u8, n.second() as u8, 0]
}

fn dir_record(extent: u32, size: u32, is_dir: bool, name: &[u8]) -> Vec<u8> {
    let mut len = 33 + name.len();
    if len % 2 == 1 {
        len += 1;
    }
    let mut r = vec![0u8; len];
    r[0] = len as u8;
    r[2..10].copy_from_slice(&both32(extent));
    r[10..18].copy_from_slice(&both32(size));
    r[18..25].copy_from_slice(&dir_datetime());
    r[25] = if is_dir { 0x02 } else { 0x00 };
    r[28..32].copy_from_slice(&both16(1));
    r[32] = name.len() as u8;
    r[33..33 + name.len()].copy_from_slice(name);
    r
}

/// Nom ISO 9660 niveau 1 (8.3, majuscules, `;1`), unique dans le volume.
fn iso_name(original: &str, used: &mut Vec<String>) -> String {
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .map(|c| c.to_ascii_uppercase())
            .map(|c| if c.is_ascii_uppercase() || c.is_ascii_digit() { c } else { '_' })
            .take(max)
            .collect()
    };
    let (stem, ext) = match original.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (original, ""),
    };
    let ext = clean(ext, 3);
    let mut stem = clean(stem, 8);
    if stem.is_empty() {
        stem = "FILE".into();
    }
    let mut n = 1;
    loop {
        let candidate = if ext.is_empty() { format!("{stem};1") } else { format!("{stem}.{ext};1") };
        if !used.contains(&candidate) {
            used.push(candidate.clone());
            return candidate;
        }
        let suffix = format!("{n}");
        stem = format!("{}{}", &stem[..stem.len().min(8 - suffix.len())], suffix);
        n += 1;
    }
}

/// Nom Joliet (UCS-2 BE, 64 caractères max).
fn joliet_name(original: &str) -> Vec<u8> {
    let cleaned: String = original
        .chars()
        .map(|c| if matches!(c, '*' | '/' | ':' | ';' | '?' | '\\') || c.is_control() { '_' } else { c })
        .collect();
    let mut out = Vec::new();
    for (i, u) in cleaned.encode_utf16().enumerate() {
        if i >= 64 {
            break;
        }
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

fn dir_sectors(records: &[Vec<u8>]) -> u32 {
    // Un enregistrement ne peut pas chevaucher deux secteurs.
    let mut sectors = 1u32;
    let mut used = 0usize;
    for r in records {
        if used + r.len() > SECTOR as usize {
            sectors += 1;
            used = 0;
        }
        used += r.len();
    }
    sectors
}

fn layout_dir(records: &[Vec<u8>], sectors: u32) -> Vec<u8> {
    let mut out = vec![0u8; (sectors as u64 * SECTOR) as usize];
    let mut pos = 0usize;
    for r in records {
        let in_sector = pos % SECTOR as usize;
        if in_sector + r.len() > SECTOR as usize {
            pos += SECTOR as usize - in_sector;
        }
        out[pos..pos + r.len()].copy_from_slice(r);
        pos += r.len();
    }
    out
}

fn path_table(root_lba: u32, little: bool) -> Vec<u8> {
    let mut t = vec![1u8, 0];
    if little {
        t.extend_from_slice(&root_lba.to_le_bytes());
        t.extend_from_slice(&1u16.to_le_bytes());
    } else {
        t.extend_from_slice(&root_lba.to_be_bytes());
        t.extend_from_slice(&1u16.to_be_bytes());
    }
    t.push(0); // nom de la racine
    t.push(0); // remplissage (longueur de nom impaire)
    t
}

#[allow(clippy::too_many_arguments)]
fn volume_descriptor(
    joliet: bool,
    volume_id: &str,
    total_sectors: u32,
    pt_size: u32,
    l_pt: u32,
    m_pt: u32,
    root_lba: u32,
    root_size: u32,
) -> Vec<u8> {
    let mut d = vec![0u8; SECTOR as usize];
    d[0] = if joliet { 2 } else { 1 };
    d[1..6].copy_from_slice(b"CD001");
    d[6] = 1;
    let text = |s: &str, len: usize| if joliet { pad_ucs2(s, len) } else { pad_ascii(s, len) };
    d[8..40].copy_from_slice(&text("PHENIX", 32));
    let vid = if joliet { volume_id.to_string() } else { volume_id.to_ascii_uppercase() };
    d[40..72].copy_from_slice(&text(&vid, 32));
    d[80..88].copy_from_slice(&both32(total_sectors));
    if joliet {
        d[88..91].copy_from_slice(&[0x25, 0x2F, 0x45]); // UCS-2 niveau 3
    }
    d[120..124].copy_from_slice(&both16(1));
    d[124..128].copy_from_slice(&both16(1));
    d[128..132].copy_from_slice(&both16(SECTOR as u16));
    d[132..140].copy_from_slice(&both32(pt_size));
    d[140..144].copy_from_slice(&l_pt.to_le_bytes());
    d[148..152].copy_from_slice(&m_pt.to_be_bytes());
    d[156..190].copy_from_slice(&dir_record(root_lba, root_size, true, &[0]));
    d[190..318].copy_from_slice(&text("", 128));
    d[318..446].copy_from_slice(&text("", 128));
    d[446..574].copy_from_slice(&text("", 128));
    d[574..702].copy_from_slice(&text("PHENIX", 128));
    d[702..739].copy_from_slice(&text("", 37));
    d[739..776].copy_from_slice(&text("", 37));
    d[776..813].copy_from_slice(&text("", 37));
    let now = dec_datetime();
    d[813..830].copy_from_slice(&now);
    d[830..847].copy_from_slice(&now);
    let mut never = [b'0'; 17];
    never[16] = 0;
    d[847..864].copy_from_slice(&never);
    d[864..881].copy_from_slice(&now);
    d[881] = 1;
    d
}

/// Construit l'ISO `out` contenant `entries` à la racine.
pub fn build_iso(out: &Path, volume_id: &str, entries: &[IsoEntry]) -> io::Result<()> {
    let mut sizes = Vec::with_capacity(entries.len());
    for e in entries {
        let len = e.len()?;
        if len > u32::MAX as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} dépasse 4 Go", e.name)));
        }
        sizes.push(len as u32);
    }

    let mut used = Vec::new();
    let iso_names: Vec<String> = entries.iter().map(|e| iso_name(&e.name, &mut used)).collect();
    let jol_names: Vec<Vec<u8>> = entries.iter().map(|e| joliet_name(&e.name)).collect();

    // Tailles des répertoires (les extents sont connus après).
    let probe = |names: &dyn Fn(usize) -> Vec<u8>| -> u32 {
        let mut recs = vec![dir_record(0, 0, true, &[0]), dir_record(0, 0, true, &[1])];
        for i in 0..entries.len() {
            recs.push(dir_record(0, 0, false, &names(i)));
        }
        dir_sectors(&recs)
    };
    let p_root_sectors = probe(&|i| iso_names[i].as_bytes().to_vec());
    let j_root_sectors = probe(&|i| jol_names[i].clone());

    // Plan : 0-15 zone système, 16 PVD, 17 SVD Joliet, 18 terminateur,
    // 19-22 tables de chemins, puis racines, puis données.
    let p_l = 19u32;
    let p_m = 20u32;
    let j_l = 21u32;
    let j_m = 22u32;
    let p_root = 23u32;
    let j_root = p_root + p_root_sectors;
    let mut next = j_root + j_root_sectors;
    let mut extents = Vec::with_capacity(entries.len());
    for &s in &sizes {
        extents.push(next);
        next += ((s as u64 + SECTOR - 1) / SECTOR).max(1) as u32;
    }
    let total = next;

    let build_root = |root_lba: u32, sectors: u32, names: &dyn Fn(usize) -> Vec<u8>| -> Vec<u8> {
        let size = sectors * SECTOR as u32;
        let mut recs = vec![dir_record(root_lba, size, true, &[0]), dir_record(root_lba, size, true, &[1])];
        for i in 0..entries.len() {
            recs.push(dir_record(extents[i], sizes[i], false, &names(i)));
        }
        layout_dir(&recs, sectors)
    };
    let p_root_data = build_root(p_root, p_root_sectors, &|i| iso_names[i].as_bytes().to_vec());
    let j_root_data = build_root(j_root, j_root_sectors, &|i| jol_names[i].clone());

    let pt_size = 10u32;
    let file = File::create(out)?;
    let mut w = BufWriter::new(file);
    w.write_all(&vec![0u8; (16 * SECTOR) as usize])?;
    w.write_all(&volume_descriptor(false, volume_id, total, pt_size, p_l, p_m, p_root, p_root_sectors * SECTOR as u32))?;
    w.write_all(&volume_descriptor(true, volume_id, total, pt_size, j_l, j_m, j_root, j_root_sectors * SECTOR as u32))?;
    let mut term = vec![0u8; SECTOR as usize];
    term[0] = 255;
    term[1..6].copy_from_slice(b"CD001");
    term[6] = 1;
    w.write_all(&term)?;
    for (lba, little) in [(p_root, true), (p_root, false), (j_root, true), (j_root, false)] {
        let mut s = vec![0u8; SECTOR as usize];
        let t = path_table(lba, little);
        s[..t.len()].copy_from_slice(&t);
        w.write_all(&s)?;
    }
    w.write_all(&p_root_data)?;
    w.write_all(&j_root_data)?;

    for (i, e) in entries.iter().enumerate() {
        let size = sizes[i] as u64;
        match &e.source {
            IsoSource::Bytes(b) => w.write_all(b)?,
            IsoSource::File(p) => {
                let mut f = File::open(p)?;
                let copied = io::copy(&mut (&mut f).take(size), &mut w)?;
                if copied != size {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{} a changé pendant la copie", e.name)));
                }
            }
        }
        let rem = size % SECTOR;
        let pad = if size == 0 { SECTOR } else if rem == 0 { 0 } else { SECTOR - rem };
        w.write_all(&vec![0u8; pad as usize])?;
    }
    w.flush()?;
    let mut f = w.into_inner().map_err(|e| e.into_error())?;
    let end = f.seek(SeekFrom::End(0))?;
    debug_assert_eq!(end, total as u64 * SECTOR);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_layout() {
        let dir = std::env::temp_dir().join(format!("phenix-iso-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("t.iso");
        build_iso(
            &out,
            "cidata",
            &[
                IsoEntry { name: "user-data".into(), source: IsoSource::Bytes(b"#cloud-config\n".to_vec()) },
                IsoEntry { name: "meta-data".into(), source: IsoSource::Bytes(b"instance-id: x\n".to_vec()) },
            ],
        )
        .unwrap();
        let data = std::fs::read(&out).unwrap();
        assert_eq!(data.len() % 2048, 0);
        assert_eq!(&data[16 * 2048 + 1..16 * 2048 + 6], b"CD001");
        assert_eq!(data[17 * 2048], 2);
        assert_eq!(data[18 * 2048], 255);
        // Le contenu du premier fichier est présent.
        assert!(data.windows(14).any(|w| w == b"#cloud-config\n"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn iso_names_are_unique() {
        let mut used = Vec::new();
        let a = iso_name("rapport-trimestriel.pdf", &mut used);
        let b = iso_name("rapport-trimestriel.pdf", &mut used);
        assert_eq!(a, "RAPPORT_.PDF;1");
        assert_ne!(a, b);
    }
}
