use std::path::Path;

/// Single-sided disc image (.ssd) — 80 tracks × 10 sectors × 256 bytes
pub struct SsdImage {
    data: Vec<u8>,
}

impl SsdImage {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let data = std::fs::read(path)?;
        Ok(Self { data })
    }

    pub fn read_sector(&self, track: u8, sector: u8) -> Option<&[u8]> {
        let offset = (track as usize * 10 + sector as usize) * 256;
        if offset + 256 <= self.data.len() {
            Some(&self.data[offset..offset + 256])
        } else {
            None
        }
    }
}
