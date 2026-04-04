use std::path::Path;

/// Floppy disc image — supports DFS and ADFS-style floppy geometries.
///
/// Layout on disk:
///   DFS SSD/DSD: tracks × sides × 10 sectors × 256 bytes
///   ADFS S/M/L: tracks × sides × 16 sectors × 256 bytes
pub struct DiscImage {
    data: Vec<u8>,
    tracks: u8,
    sectors: u8, // sectors per track (typically 10 for DFS)
    sec_sz: u16, // bytes per sector (typically 256)
    sides: u8,
    double_density: bool,
    write_protected: bool,
    sector_flags: Vec<SectorFlags>,
}

#[derive(Clone, Copy, Debug, Default)]
struct SectorFlags {
    bad_header_crc: bool,
    bad_data_crc: bool,
}

impl DiscImage {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let data = std::fs::read(path)?;
        let write_protected = std::fs::metadata(path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        let size = data.len();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());

        // Detect geometry from file size / extension.
        let (sides, sectors, sec_sz, double_density) = match size {
            204800 => (1u8, 10u8, 256u16, false), // standard SSD
            409600 => (2u8, 10u8, 256u16, false), // standard DSD
            163840 => (1u8, 16u8, 256u16, true),  // ADFS S
            327680 => (1u8, 16u8, 256u16, true),  // ADFS M
            655360 => (2u8, 16u8, 256u16, true),  // ADFS L
            _ => {
                // Best-effort: trust extension first when available.
                let ss = 256u16;
                let (spt, inferred_sides, double_density) = match ext.as_deref() {
                    Some("dsd") => (10u8, 2u8, false),
                    Some("ssd") => (10u8, 1u8, false),
                    Some("adl") | Some("adf") => {
                        let adfs_track_bytes = 16usize * ss as usize;
                        let sides = if size % (adfs_track_bytes * 2) == 0
                            && size >= adfs_track_bytes * 80
                        {
                            2u8
                        } else {
                            1u8
                        };
                        (16u8, sides, true)
                    }
                    _ => {
                        let dfs_track_bytes = 10usize * ss as usize;
                        let adfs_track_bytes = 16usize * ss as usize;
                        if size % (adfs_track_bytes * 2) == 0 && size >= adfs_track_bytes * 80 {
                            (16u8, 2u8, true)
                        } else if size % adfs_track_bytes == 0 && size >= adfs_track_bytes * 40 {
                            (16u8, 1u8, true)
                        } else if size % (dfs_track_bytes * 2) == 0 {
                            (10u8, 2u8, false)
                        } else {
                            (10u8, 1u8, false)
                        }
                    }
                };
                (inferred_sides, spt, ss, double_density)
            }
        };
        let track_span = sectors as usize * sec_sz as usize * sides as usize;
        let tracks = ((size + track_span.saturating_sub(1)) / track_span).clamp(1, 255) as u8;

        Ok(Self {
            data,
            tracks,
            sectors,
            sec_sz,
            sides,
            double_density,
            write_protected,
            sector_flags: vec![
                SectorFlags::default();
                tracks as usize * sides as usize * sectors as usize
            ],
        })
    }

    fn sector_index(&self, track: u8, side: u8, sector: u8) -> Option<usize> {
        if track >= self.tracks || side >= self.sides || sector >= self.sectors {
            return None;
        }
        Some(
            (track as usize * self.sides as usize + side as usize) * self.sectors as usize
                + sector as usize,
        )
    }

    /// Read one sector. Returns None if out of range or disc image too small.
    pub fn read_sector(&self, track: u8, side: u8, sector: u8) -> Option<&[u8]> {
        if track >= self.tracks || side >= self.sides || sector >= self.sectors {
            return None;
        }
        let ss = self.sec_sz as usize;
        let spt = self.sectors as usize;
        // Interleaved layout: track 0 side 0, track 0 side 1, track 1 side 0, ...
        // For SSD (sides=1) this reduces to: track * spt * ss (same as sequential).
        let offset = (track as usize * self.sides as usize + side as usize) * spt * ss
            + sector as usize * ss;
        if offset + ss <= self.data.len() {
            Some(&self.data[offset..offset + ss])
        } else {
            None
        }
    }

    pub fn write_sector(&mut self, track: u8, side: u8, sector: u8, data: &[u8]) -> bool {
        if track >= self.tracks
            || side >= self.sides
            || sector >= self.sectors
            || data.len() != self.sec_sz as usize
        {
            return false;
        }
        let ss = self.sec_sz as usize;
        let spt = self.sectors as usize;
        let offset = (track as usize * self.sides as usize + side as usize) * spt * ss
            + sector as usize * ss;
        if offset + ss > self.data.len() {
            return false;
        }
        self.data[offset..offset + ss].copy_from_slice(data);
        true
    }

    pub fn track_data(&self, track: u8, side: u8) -> Option<Vec<u8>> {
        if track >= self.tracks || side >= self.sides {
            return None;
        }
        let ss = self.sec_sz as usize;
        let spt = self.sectors as usize;
        let start = (track as usize * self.sides as usize + side as usize) * spt * ss;
        let end = start + spt * ss;
        if end <= self.data.len() {
            Some(self.data[start..end].to_vec())
        } else {
            None
        }
    }

    pub fn write_track_data(&mut self, track: u8, side: u8, data: &[u8]) -> bool {
        if track >= self.tracks || side >= self.sides {
            return false;
        }
        let ss = self.sec_sz as usize;
        let spt = self.sectors as usize;
        let track_len = spt * ss;
        if data.len() != track_len {
            return false;
        }
        let start = (track as usize * self.sides as usize + side as usize) * track_len;
        let end = start + track_len;
        if end > self.data.len() {
            return false;
        }
        self.data[start..end].copy_from_slice(data);
        true
    }

    pub fn sector_size(&self) -> usize {
        self.sec_sz as usize
    }

    pub fn sector_size_code(&self) -> u8 {
        match self.sec_sz {
            128 => 0,
            256 => 1,
            512 => 2,
            1024 => 3,
            _ => 1,
        }
    }

    pub fn sectors_per_track(&self) -> u8 {
        self.sectors
    }

    pub fn is_double_density(&self) -> bool {
        self.double_density
    }

    pub fn is_write_protected(&self) -> bool {
        self.write_protected
    }

    pub fn sector_has_header_crc_error(&self, track: u8, side: u8, sector: u8) -> bool {
        self.sector_index(track, side, sector)
            .map(|idx| self.sector_flags[idx].bad_header_crc)
            .unwrap_or(false)
    }

    pub fn sector_has_data_crc_error(&self, track: u8, side: u8, sector: u8) -> bool {
        self.sector_index(track, side, sector)
            .map(|idx| self.sector_flags[idx].bad_data_crc)
            .unwrap_or(false)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mark_sector_header_crc_error(&mut self, track: u8, side: u8, sector: u8) -> bool {
        let Some(idx) = self.sector_index(track, side, sector) else {
            return false;
        };
        self.sector_flags[idx].bad_header_crc = true;
        true
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mark_sector_data_crc_error(&mut self, track: u8, side: u8, sector: u8) -> bool {
        let Some(idx) = self.sector_index(track, side, sector) else {
            return false;
        };
        self.sector_flags[idx].bad_data_crc = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{DiscImage, SectorFlags};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn make_temp_path(suffix: &str) -> PathBuf {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("bbc_disc_image_{now}_{seq}{suffix}"))
    }

    #[test]
    fn load_nonstandard_dsd_size_uses_two_sides() {
        let path = make_temp_path(".dsd");
        fs::write(&path, vec![0u8; 403_200]).expect("write temp dsd");
        let disc = DiscImage::load(&path).expect("load dsd");
        fs::remove_file(&path).ok();

        assert_eq!(disc.sides, 2, ".dsd should be treated as double-sided");
        assert_eq!(disc.sectors, 10);
        assert_eq!(disc.sec_sz, 256);
        assert!(disc.tracks >= 79);
    }

    #[test]
    fn read_sector_uses_interleaved_dsd_layout() {
        let ss = 256usize;
        let spt = 10usize;
        let tracks = 2usize;
        let sides = 2usize;
        let mut data = vec![0u8; tracks * sides * spt * ss];

        for track in 0..tracks {
            for side in 0..sides {
                for sector in 0..spt {
                    let offset = (track * sides + side) * spt * ss + sector * ss;
                    data[offset] = ((track as u8) << 4) | ((side as u8) << 3) | sector as u8;
                }
            }
        }

        let disc = DiscImage {
            data,
            tracks: tracks as u8,
            sectors: spt as u8,
            sec_sz: ss as u16,
            sides: sides as u8,
            double_density: false,
            write_protected: false,
            sector_flags: vec![SectorFlags::default(); tracks * sides * spt],
        };

        assert_eq!(disc.read_sector(0, 0, 0).unwrap()[0], 0x00);
        assert_eq!(disc.read_sector(0, 1, 0).unwrap()[0], 0x08);
        assert_eq!(disc.read_sector(1, 0, 0).unwrap()[0], 0x10);
        assert_eq!(disc.read_sector(1, 1, 9).unwrap()[0], 0x19);
    }

    #[test]
    fn write_sector_updates_backing_data() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };
        let sector = vec![0xA5; 256];
        assert!(disc.write_sector(0, 0, 3, &sector));
        assert_eq!(disc.read_sector(0, 0, 3).unwrap(), sector.as_slice());
    }

    #[test]
    fn track_data_round_trips() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };
        let mut track = vec![0u8; 2560];
        for (i, byte) in track.iter_mut().enumerate() {
            *byte = (i & 0xFF) as u8;
        }
        assert!(disc.write_track_data(1, 0, &track));
        assert_eq!(disc.track_data(1, 0).unwrap(), track);
    }

    #[test]
    fn load_adfs_m_size_uses_sixteen_sector_geometry() {
        let path = make_temp_path(".adl");
        fs::write(&path, vec![0u8; 327_680]).expect("write temp adl");
        let disc = DiscImage::load(&path).expect("load adl");
        fs::remove_file(&path).ok();

        assert_eq!(disc.sides, 1);
        assert_eq!(disc.sectors, 16);
        assert_eq!(disc.sec_sz, 256);
        assert!(disc.double_density);
        assert_eq!(disc.tracks, 80);
    }

    #[test]
    fn load_adfs_l_size_uses_double_sided_geometry() {
        let path = make_temp_path(".adl");
        fs::write(&path, vec![0u8; 655_360]).expect("write temp adl");
        let disc = DiscImage::load(&path).expect("load adl");
        fs::remove_file(&path).ok();

        assert_eq!(disc.sides, 2);
        assert_eq!(disc.sectors, 16);
        assert_eq!(disc.sec_sz, 256);
        assert!(disc.double_density);
        assert_eq!(disc.tracks, 80);
    }

    #[test]
    fn sector_crc_flags_are_addressable_per_sector() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };

        assert!(disc.mark_sector_header_crc_error(0, 0, 3));
        assert!(disc.mark_sector_data_crc_error(1, 0, 4));
        assert!(disc.sector_has_header_crc_error(0, 0, 3));
        assert!(!disc.sector_has_header_crc_error(0, 0, 4));
        assert!(disc.sector_has_data_crc_error(1, 0, 4));
        assert!(!disc.sector_has_data_crc_error(1, 0, 3));
    }
}
