use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Floppy disc image — supports DFS and ADFS-style floppy geometries.
///
/// Layout on disk:
///   DFS SSD/DSD: tracks × sides × 10 sectors × 256 bytes
///   ADFS S/M/L: tracks × sides × 16 sectors × 256 bytes
#[derive(Clone)]
pub struct DiscImage {
    data: Vec<u8>,
    tracks: u8,
    sectors: u8, // sectors per track (typically 10 for DFS)
    sec_sz: u16, // bytes per sector (typically 256)
    sides: u8,
    double_density: bool,
    write_protected: bool,
    formatted_tracks: Vec<Option<Vec<u8>>>,
    formatted_track_weak_masks: Vec<Option<Vec<bool>>>,
    formatted_track_byte_phases: Vec<usize>,
    raw_tracks: Vec<Option<RawTrack>>,
    sector_headers: Vec<SectorHeader>,
    sector_flags: Vec<SectorFlags>,
}

#[derive(Clone, Debug)]
pub struct TrackRecord {
    pub physical_sector: u8,
    pub header: SectorHeader,
    pub data_len: usize,
    pub bad_header_crc: bool,
    pub bad_data_crc: bool,
    pub deleted_data_mark: bool,
    pub is_mfm: bool,
    pub id_pos_bit_offset: usize,
    pub data_pos_bit_offset: usize,
}

#[derive(Clone, Debug)]
struct RawTrack {
    bit_length: usize,
    records: Vec<TrackRecord>,
}

#[derive(Clone, Debug)]
struct DecodedTrackBytes {
    bytes: Vec<u8>,
    weak_mask: Vec<bool>,
    byte_phase: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SectorHeader {
    pub track: u8,
    pub side: u8,
    pub sector: u8,
    pub size_code: u8,
}

#[derive(Clone, Copy, Debug, Default)]
struct SectorFlags {
    bad_header_crc: bool,
    bad_data_crc: bool,
    deleted_data_mark: bool,
}

#[derive(Deserialize)]
struct DiscImageMetadata {
    #[serde(default)]
    sectors: Vec<SectorMetadata>,
    #[serde(default)]
    formatted_tracks: Vec<FormattedTrackMetadata>,
}

#[derive(Deserialize)]
struct SectorMetadata {
    track: u8,
    #[serde(default)]
    side: u8,
    sector: u8,
    header_track: Option<u8>,
    header_side: Option<u8>,
    header_sector: Option<u8>,
    header_size_code: Option<u8>,
    #[serde(default)]
    bad_header_crc: bool,
    #[serde(default)]
    bad_data_crc: bool,
    #[serde(default)]
    deleted_data_mark: bool,
}

#[derive(Deserialize)]
struct FormattedTrackMetadata {
    track: u8,
    #[serde(default)]
    side: u8,
    bytes_hex: String,
}

impl DiscImage {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("hfe"))
        {
            return Self::load_hfe(path);
        }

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

        let sector_count = tracks as usize * sides as usize * sectors as usize;
        let mut image = Self {
            data,
            tracks,
            sectors,
            sec_sz,
            sides,
            double_density,
            write_protected,
            formatted_tracks: vec![None; tracks as usize * sides as usize],
            formatted_track_weak_masks: vec![None; tracks as usize * sides as usize],
            formatted_track_byte_phases: vec![0; tracks as usize * sides as usize],
            raw_tracks: vec![None; tracks as usize * sides as usize],
            sector_headers: Vec::with_capacity(sector_count),
            sector_flags: vec![SectorFlags::default(); sector_count],
        };
        image.initialize_sector_headers();

        image.load_sector_metadata(path)?;
        Ok(image)
    }

    fn load_hfe(path: &Path) -> std::io::Result<Self> {
        let data = std::fs::read(path)?;
        if data.len() < 512 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HFE file missing header",
            ));
        }

        let header = std::str::from_utf8(&data[..8]).map_err(std::io::Error::other)?;
        let is_v3 = match header {
            "HXCPICFE" => false,
            "HXCHFEV3" => true,
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("HFE file bad header '{header}'"),
                ));
            }
        };
        if data[8] != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HFE file revision not 0",
            ));
        }
        if !matches!(data[11], 0 | 2 | 0xFF) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unsupported HFE encoding {}", data[11]),
            ));
        }

        let tracks = data[9].max(1);
        let sides = data[10].clamp(1, 2);
        let lut_offset = 512usize * u16::from_le_bytes([data[18], data[19]]) as usize;
        if lut_offset + 512 > data.len() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HFE LUT doesn't fit",
            ));
        }

        let metadata = &data[lut_offset..lut_offset + 512];
        let mut decoded_tracks = Vec::with_capacity(tracks as usize * sides as usize);
        let mut inferred_sectors = 0u8;
        let mut inferred_sector_size = 256usize;
        let mut inferred_double_density = false;

        for track in 0..tracks {
            let index = track as usize * 4;
            let offset =
                512usize * u16::from_le_bytes([metadata[index], metadata[index + 1]]) as usize;
            let length = u16::from_le_bytes([metadata[index + 2], metadata[index + 3]]) as usize;
            if offset + length > data.len() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("HFE track {track} doesn't fit in file"),
                ));
            }
            let track_data = &data[offset..offset + length];
            for side in 0..sides {
                let decoded = decode_hfe_track_side(track_data, side as usize, is_v3)?;
                let parsed = parse_ibm_track_pulses(&decoded);
                let formatted_track =
                    decode_pulse_track_bytes(&decoded, &parsed.entries, parsed.double_density);
                inferred_sectors = inferred_sectors.max(parsed.entries.len() as u8);
                inferred_double_density |= parsed.double_density;
                for entry in &parsed.entries {
                    inferred_sector_size = inferred_sector_size.max(entry.data.len());
                }
                decoded_tracks.push((formatted_track, parsed));
            }
        }

        let sector_size = inferred_sector_size.max(128).next_power_of_two().min(1024);
        let sectors = inferred_sectors.max(10);
        let write_protected = std::fs::metadata(path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        let mut image = Self {
            data: vec![0u8; tracks as usize * sides as usize * sectors as usize * sector_size],
            tracks,
            sectors,
            sec_sz: sector_size as u16,
            sides,
            double_density: inferred_double_density,
            write_protected,
            formatted_tracks: vec![None; tracks as usize * sides as usize],
            formatted_track_weak_masks: vec![None; tracks as usize * sides as usize],
            formatted_track_byte_phases: vec![0; tracks as usize * sides as usize],
            raw_tracks: vec![None; tracks as usize * sides as usize],
            sector_headers: Vec::with_capacity(tracks as usize * sides as usize * sectors as usize),
            sector_flags: vec![
                SectorFlags::default();
                tracks as usize * sides as usize * sectors as usize
            ],
        };
        image.initialize_sector_headers();

        for track in 0..tracks {
            for side in 0..sides {
                let idx = track as usize * sides as usize + side as usize;
                let (formatted_track, parsed) = &decoded_tracks[idx];
                if !parsed.entries.is_empty() {
                    image.apply_parsed_track_entries(track, side, &parsed.entries);
                    image.formatted_tracks[idx] = Some(formatted_track.bytes.clone());
                    image.formatted_track_weak_masks[idx] = Some(formatted_track.weak_mask.clone());
                    image.formatted_track_byte_phases[idx] = formatted_track.byte_phase;
                    image.raw_tracks[idx] = Some(RawTrack {
                        bit_length: parsed.bit_length,
                        records: parsed
                            .entries
                            .iter()
                            .enumerate()
                            .map(|(physical_sector, entry)| TrackRecord {
                                physical_sector: physical_sector as u8,
                                header: entry.header,
                                data_len: entry.data.len(),
                                bad_header_crc: entry.bad_header_crc,
                                bad_data_crc: entry.bad_data_crc,
                                deleted_data_mark: entry.deleted_data_mark,
                                is_mfm: entry.is_mfm,
                                id_pos_bit_offset: entry.id_pos_bit_offset,
                                data_pos_bit_offset: entry.data_pos_bit_offset,
                            })
                            .collect(),
                    });
                }
            }
        }

        Ok(image)
    }

    fn metadata_sidecar_path(path: &Path) -> Option<PathBuf> {
        let file_name = path.file_name()?.to_string_lossy();
        Some(path.with_file_name(format!("{file_name}.proton.json")))
    }

    fn load_sector_metadata(&mut self, disc_path: &Path) -> std::io::Result<()> {
        let Some(sidecar_path) = Self::metadata_sidecar_path(disc_path) else {
            return Ok(());
        };
        if !sidecar_path.exists() {
            return Ok(());
        }

        let metadata_bytes = std::fs::read(&sidecar_path)?;
        let metadata: DiscImageMetadata =
            serde_json::from_slice(&metadata_bytes).map_err(std::io::Error::other)?;

        for sector in metadata.sectors {
            let Some(idx) = self.sector_index(sector.track, sector.side, sector.sector) else {
                continue;
            };
            let header = &mut self.sector_headers[idx];
            header.track = sector.header_track.unwrap_or(sector.track);
            header.side = sector.header_side.unwrap_or(sector.side);
            header.sector = sector.header_sector.unwrap_or(sector.sector);
            if let Some(size_code) = sector.header_size_code {
                header.size_code = size_code;
            }
            let flags = &mut self.sector_flags[idx];
            flags.bad_header_crc = sector.bad_header_crc;
            flags.bad_data_crc = sector.bad_data_crc;
            flags.deleted_data_mark = sector.deleted_data_mark;
        }

        for track in metadata.formatted_tracks {
            let Some(idx) = self.track_index(track.track, track.side) else {
                continue;
            };
            self.formatted_tracks[idx] =
                Some(parse_hex_bytes(&track.bytes_hex).map_err(|message| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
                })?);
        }

        Ok(())
    }

    fn initialize_sector_headers(&mut self) {
        self.sector_headers.clear();
        let size_code = self.sector_size_code();
        for track in 0..self.tracks {
            for side in 0..self.sides {
                for sector in 0..self.sectors {
                    self.sector_headers.push(SectorHeader {
                        track,
                        side,
                        sector,
                        size_code,
                    });
                }
            }
        }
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

    fn track_index(&self, track: u8, side: u8) -> Option<usize> {
        if track >= self.tracks || side >= self.sides {
            return None;
        }
        Some(track as usize * self.sides as usize + side as usize)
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

    pub fn find_sector_by_header(&self, track: u8, side: u8, sector_id: u8) -> Option<u8> {
        (0..self.sectors).find(|&physical_sector| {
            self.sector_index(track, side, physical_sector)
                .and_then(|idx| self.sector_headers.get(idx))
                .map(|header| {
                    header.track == track && header.side == side && header.sector == sector_id
                })
                .unwrap_or(false)
        })
    }

    pub fn read_sector_by_header(&self, track: u8, side: u8, sector_id: u8) -> Option<&[u8]> {
        let physical_sector = self.find_sector_by_header(track, side, sector_id)?;
        self.read_sector(track, side, physical_sector)
    }

    pub fn find_sector_matching_id(
        &self,
        physical_track: u8,
        side: u8,
        header_track: u8,
        sector_id: u8,
    ) -> Option<u8> {
        let mut first_match = None;
        for physical_sector in 0..self.sectors {
            let Some(idx) = self.sector_index(physical_track, side, physical_sector) else {
                continue;
            };
            let Some(header) = self.sector_headers.get(idx) else {
                continue;
            };
            if header.track == header_track && header.sector == sector_id {
                first_match.get_or_insert(physical_sector);
                if !self
                    .sector_flags
                    .get(idx)
                    .map(|flags| flags.bad_header_crc)
                    .unwrap_or(false)
                {
                    return Some(physical_sector);
                }
            }
        }
        first_match
    }

    pub fn read_sector_matching_id(
        &self,
        physical_track: u8,
        side: u8,
        header_track: u8,
        sector_id: u8,
    ) -> Option<&[u8]> {
        let physical_sector =
            self.find_sector_matching_id(physical_track, side, header_track, sector_id)?;
        self.read_sector(physical_track, side, physical_sector)
    }

    pub fn sector_header(&self, track: u8, side: u8, physical_sector: u8) -> Option<SectorHeader> {
        let idx = self.sector_index(track, side, physical_sector)?;
        self.sector_headers.get(idx).copied()
    }

    pub fn set_sector_header(
        &mut self,
        track: u8,
        side: u8,
        physical_sector: u8,
        header: SectorHeader,
    ) -> bool {
        let Some(idx) = self.sector_index(track, side, physical_sector) else {
            return false;
        };
        self.sector_headers[idx] = header;
        true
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
        self.update_preserved_track_after_sector_write(track, side, sector, data);
        true
    }

    pub fn write_sector_by_header(
        &mut self,
        track: u8,
        side: u8,
        sector_id: u8,
        data: &[u8],
    ) -> bool {
        let Some(physical_sector) = self.find_sector_by_header(track, side, sector_id) else {
            return false;
        };
        self.write_sector(track, side, physical_sector, data)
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

    pub fn formatted_track_data(&self, track: u8, side: u8) -> Option<Vec<u8>> {
        let idx = self.track_index(track, side)?;
        self.formatted_tracks.get(idx)?.clone()
    }

    pub fn track_count(&self) -> u8 {
        self.tracks
    }

    pub fn track_is_double_density(&self, track: u8, side: u8) -> Option<bool> {
        if let Some(records) = self.track_records(track, side) {
            if let Some(first) = records.first() {
                return Some(first.is_mfm);
            }
        }
        if self.track_index(track, side).is_some() {
            Some(self.double_density)
        } else {
            None
        }
    }

    pub fn formatted_track_data_for_read(
        &self,
        track: u8,
        side: u8,
        weak_seed: &mut u32,
    ) -> Option<Vec<u8>> {
        let idx = self.track_index(track, side)?;
        let mut bytes = self.formatted_tracks.get(idx)?.clone()?;
        if let Some(Some(weak_mask)) = self.formatted_track_weak_masks.get(idx) {
            for (byte, is_weak) in bytes.iter_mut().zip(weak_mask.iter().copied()) {
                if is_weak {
                    *byte = next_weak_byte(weak_seed);
                }
            }
        }
        Some(bytes)
    }

    pub fn track_bit_length(&self, track: u8, side: u8) -> Option<usize> {
        let idx = self.track_index(track, side)?;
        self.raw_tracks
            .get(idx)?
            .as_ref()
            .map(|track| track.bit_length)
    }

    pub fn track_records(&self, track: u8, side: u8) -> Option<&[TrackRecord]> {
        let idx = self.track_index(track, side)?;
        self.raw_tracks
            .get(idx)?
            .as_ref()
            .map(|track| track.records.as_slice())
    }

    pub fn find_track_record_matching_id(
        &self,
        physical_track: u8,
        side: u8,
        header_track: u8,
        sector_id: u8,
    ) -> Option<&TrackRecord> {
        self.track_records(physical_track, side)?
            .iter()
            .find(|record| record.header.track == header_track && record.header.sector == sector_id)
    }

    pub fn set_formatted_track_data(&mut self, track: u8, side: u8, data: Vec<u8>) -> bool {
        let Some(idx) = self.track_index(track, side) else {
            return false;
        };
        self.formatted_tracks[idx] = Some(data);
        self.formatted_track_weak_masks[idx] = None;
        self.formatted_track_byte_phases[idx] = 0;
        true
    }

    pub fn ingest_formatted_track_data(&mut self, track: u8, side: u8, track_bytes: &[u8]) -> bool {
        if track >= self.tracks || side >= self.sides {
            return false;
        }

        let parsed = parse_ibm_track_bytes(track_bytes);
        if parsed.is_empty() {
            return false;
        }

        if !self.apply_parsed_track_entries(track, side, &parsed) {
            return false;
        }
        let Some(idx) = self.track_index(track, side) else {
            return false;
        };
        let pulse_bits_per_byte = parsed
            .first()
            .map(|entry| if entry.is_mfm { 16 } else { 32 })
            .unwrap_or_else(|| if self.double_density { 16 } else { 32 });
        self.raw_tracks[idx] = Some(RawTrack {
            bit_length: track_bytes.len() * pulse_bits_per_byte,
            records: parsed
                .iter()
                .enumerate()
                .map(|(physical_sector, entry)| TrackRecord {
                    physical_sector: physical_sector as u8,
                    header: entry.header,
                    data_len: entry.data.len(),
                    bad_header_crc: entry.bad_header_crc,
                    bad_data_crc: entry.bad_data_crc,
                    deleted_data_mark: entry.deleted_data_mark,
                    is_mfm: entry.is_mfm,
                    id_pos_bit_offset: entry.id_pos_bit_offset,
                    data_pos_bit_offset: entry.data_pos_bit_offset,
                })
                .collect(),
        });
        self.formatted_tracks[idx] = Some(track_bytes.to_vec());
        self.formatted_track_weak_masks[idx] = Some(vec![false; track_bytes.len()]);
        self.formatted_track_byte_phases[idx] = 0;
        true
    }

    fn apply_parsed_track_entries(
        &mut self,
        track: u8,
        side: u8,
        parsed: &[ParsedSectorEntry],
    ) -> bool {
        if track >= self.tracks || side >= self.sides {
            return false;
        }

        let sector_len = self.sector_size();
        let mut physical_sector = 0u8;
        for entry in parsed.iter().take(self.sectors as usize) {
            let mut sector_data = vec![0u8; sector_len];
            let copy_len = sector_len.min(entry.data.len());
            sector_data[..copy_len].copy_from_slice(&entry.data[..copy_len]);
            if !self.write_sector(track, side, physical_sector, &sector_data) {
                return false;
            }
            if !self.set_sector_header(track, side, physical_sector, entry.header) {
                return false;
            }
            if !self.set_sector_flags(
                track,
                side,
                physical_sector,
                entry.bad_header_crc,
                entry.bad_data_crc,
                entry.deleted_data_mark,
            ) {
                return false;
            }
            physical_sector = physical_sector.wrapping_add(1);
        }
        true
    }

    fn update_preserved_track_after_sector_write(
        &mut self,
        track: u8,
        side: u8,
        physical_sector: u8,
        data: &[u8],
    ) {
        let Some(track_idx) = self.track_index(track, side) else {
            return;
        };
        let Some(formatted_bytes) = self
            .formatted_tracks
            .get_mut(track_idx)
            .and_then(Option::as_mut)
        else {
            return;
        };
        let Some(raw_track) = self.raw_tracks.get_mut(track_idx).and_then(Option::as_mut) else {
            return;
        };
        let Some(record) = raw_track
            .records
            .iter_mut()
            .find(|record| record.physical_sector == physical_sector)
        else {
            return;
        };

        let pulse_bits_per_byte = if record.is_mfm { 16 } else { 32 };
        let byte_phase = self.formatted_track_byte_phases[track_idx];
        let Some(data_start) = preserved_track_byte_offset(
            record.data_pos_bit_offset,
            byte_phase,
            pulse_bits_per_byte,
        ) else {
            return;
        };
        let data_end = data_start.saturating_add(record.data_len.min(data.len()));
        if data_end + 2 > formatted_bytes.len() || data_start == 0 {
            return;
        }

        formatted_bytes[data_start - 1] = 0xFB;
        formatted_bytes[data_start..data_end].copy_from_slice(&data[..data_end - data_start]);
        let crc = if record.is_mfm {
            crc16_ccitt_prefixed(0xFB, &formatted_bytes[data_start..data_end])
        } else {
            crc16_ccitt_fm_prefixed(0xFB, &formatted_bytes[data_start..data_end])
        };
        formatted_bytes[data_end] = crc[0];
        formatted_bytes[data_end + 1] = crc[1];

        if let Some(Some(weak_mask)) = self.formatted_track_weak_masks.get_mut(track_idx) {
            let weak_end = (data_end + 2).min(weak_mask.len());
            for is_weak in &mut weak_mask[data_start - 1..weak_end] {
                *is_weak = false;
            }
        }

        let bad_header_crc = record.bad_header_crc;
        record.bad_data_crc = false;
        record.deleted_data_mark = false;
        record.data_len = data_end - data_start;
        if let Some(sector_idx) = self.sector_index(track, side, physical_sector) {
            self.sector_flags[sector_idx].bad_header_crc = bad_header_crc;
            self.sector_flags[sector_idx].bad_data_crc = false;
            self.sector_flags[sector_idx].deleted_data_mark = false;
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
        if let Some(idx) = self.track_index(track, side) {
            self.formatted_tracks[idx] = None;
            self.formatted_track_weak_masks[idx] = None;
            self.formatted_track_byte_phases[idx] = 0;
            self.raw_tracks[idx] = None;
        }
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

    pub fn inferred_track_step(&self) -> u8 {
        if self.tracks > 42 {
            return 1;
        }
        let mut direct_score = 0usize;
        let mut double_step_score = 0usize;
        let mut even_nonempty = 0usize;
        let mut odd_nonempty = 0usize;

        for physical_track in 0..self.tracks {
            let Some(track_records) = self.track_records(physical_track, 0) else {
                continue;
            };
            let Some(first) = track_records.first() else {
                continue;
            };
            if physical_track % 2 == 0 {
                even_nonempty += 1;
            } else {
                odd_nonempty += 1;
            }
            if first.header.track == physical_track {
                direct_score += 1;
            }
            if physical_track % 2 == 0 && first.header.track == (physical_track / 2) {
                double_step_score += 1;
            }
        }

        if double_step_score >= 8
            && double_step_score > direct_score
            && even_nonempty > odd_nonempty.saturating_mul(2)
        {
            2
        } else {
            1
        }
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

    pub fn sector_has_deleted_data_mark(&self, track: u8, side: u8, sector: u8) -> bool {
        self.sector_index(track, side, sector)
            .map(|idx| self.sector_flags[idx].deleted_data_mark)
            .unwrap_or(false)
    }

    pub fn set_sector_flags(
        &mut self,
        track: u8,
        side: u8,
        physical_sector: u8,
        bad_header_crc: bool,
        bad_data_crc: bool,
        deleted_data_mark: bool,
    ) -> bool {
        let Some(idx) = self.sector_index(track, side, physical_sector) else {
            return false;
        };
        self.sector_flags[idx] = SectorFlags {
            bad_header_crc,
            bad_data_crc,
            deleted_data_mark,
        };
        true
    }

    pub fn mark_sector_header_crc_error(&mut self, track: u8, side: u8, sector: u8) -> bool {
        let Some(idx) = self.sector_index(track, side, sector) else {
            return false;
        };
        self.sector_flags[idx].bad_header_crc = true;
        true
    }

    pub fn mark_sector_data_crc_error(&mut self, track: u8, side: u8, sector: u8) -> bool {
        let Some(idx) = self.sector_index(track, side, sector) else {
            return false;
        };
        self.sector_flags[idx].bad_data_crc = true;
        true
    }

    pub fn mark_sector_deleted_data_mark(&mut self, track: u8, side: u8, sector: u8) -> bool {
        let Some(idx) = self.sector_index(track, side, sector) else {
            return false;
        };
        self.sector_flags[idx].deleted_data_mark = true;
        true
    }
}

fn parse_hex_bytes(value: &str) -> Result<Vec<u8>, String> {
    let compact: String = value
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    if !compact.len().is_multiple_of(2) {
        return Err("formatted track hex must contain an even number of digits".to_string());
    }

    compact
        .as_bytes()
        .chunks(2)
        .map(|chunk| {
            let text =
                std::str::from_utf8(chunk).map_err(|_| "invalid utf-8 in hex".to_string())?;
            u8::from_str_radix(text, 16)
                .map_err(|_| format!("invalid hex byte '{text}' in formatted track metadata"))
        })
        .collect()
}

#[derive(Debug)]
struct ParsedSectorEntry {
    header: SectorHeader,
    data: Vec<u8>,
    bad_header_crc: bool,
    bad_data_crc: bool,
    deleted_data_mark: bool,
    is_mfm: bool,
    id_pos_bit_offset: usize,
    data_pos_bit_offset: usize,
}

struct ParsedTrack {
    entries: Vec<ParsedSectorEntry>,
    double_density: bool,
    bit_length: usize,
}

struct HfePulseTrack {
    pulses: Vec<u32>,
    bit_length: usize,
    weak_bits: Vec<bool>,
}

fn parse_ibm_track_bytes(track_bytes: &[u8]) -> Vec<ParsedSectorEntry> {
    let mut entries = Vec::new();
    let mut search_start = 0usize;

    while let Some((id_mark_pos, is_mfm)) = find_next_id_marker(track_bytes, search_start) {
        if id_mark_pos + 6 >= track_bytes.len() {
            break;
        }
        let header = SectorHeader {
            track: track_bytes[id_mark_pos + 1],
            side: track_bytes[id_mark_pos + 2],
            sector: track_bytes[id_mark_pos + 3],
            size_code: track_bytes[id_mark_pos + 4],
        };
        let expected_id_crc = if is_mfm {
            crc16_ccitt_bytes(&[
                0xFE,
                header.track,
                header.side,
                header.sector,
                header.size_code,
            ])
        } else {
            crc16_ccitt_fm_bytes(&[
                0xFE,
                header.track,
                header.side,
                header.sector,
                header.size_code,
            ])
        };
        let bad_header_crc = track_bytes[id_mark_pos + 5] != expected_id_crc[0]
            || track_bytes[id_mark_pos + 6] != expected_id_crc[1];

        let Some(data_mark_pos) = find_next_data_mark(track_bytes, id_mark_pos + 7, is_mfm) else {
            break;
        };
        let data_mark = track_bytes[data_mark_pos];
        let sector_len = sector_size_from_code(header.size_code);
        let data_start = data_mark_pos + 1;
        let data_end = data_start + sector_len;
        if data_end + 2 > track_bytes.len() {
            break;
        }
        let data = track_bytes[data_start..data_end].to_vec();
        let expected_data_crc = if is_mfm {
            crc16_ccitt_prefixed(data_mark, &data)
        } else {
            crc16_ccitt_fm_prefixed(data_mark, &data)
        };
        let bad_data_crc = track_bytes[data_end] != expected_data_crc[0]
            || track_bytes[data_end + 1] != expected_data_crc[1];
        let pulse_bits_per_byte = if is_mfm { 16 } else { 32 };

        entries.push(ParsedSectorEntry {
            header,
            data,
            bad_header_crc,
            bad_data_crc,
            deleted_data_mark: data_mark == 0xF8,
            is_mfm,
            id_pos_bit_offset: (id_mark_pos + 1) * pulse_bits_per_byte,
            data_pos_bit_offset: (data_mark_pos + 1) * pulse_bits_per_byte,
        });
        search_start = data_end + 2;
    }

    entries
}

fn sector_size_from_code(size_code: u8) -> usize {
    match size_code {
        0 => 128,
        1 => 256,
        2 => 512,
        3 => 1024,
        other if other < 8 => 128usize << other,
        _ => 256,
    }
}

fn crc16_ccitt_prefixed(prefix: u8, bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xCDB4;
    crc = crc16_ccitt_add_byte(crc, prefix);
    for &byte in bytes {
        crc = crc16_ccitt_add_byte(crc, byte);
    }
    [(crc >> 8) as u8, crc as u8]
}

fn crc16_ccitt_bytes(bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xCDB4;
    for &byte in bytes {
        crc = crc16_ccitt_add_byte(crc, byte);
    }
    [(crc >> 8) as u8, crc as u8]
}

fn crc16_ccitt_fm_prefixed(prefix: u8, bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xFFFF;
    crc = crc16_ccitt_add_byte(crc, prefix);
    for &byte in bytes {
        crc = crc16_ccitt_add_byte(crc, byte);
    }
    [(crc >> 8) as u8, crc as u8]
}

fn crc16_ccitt_fm_bytes(bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xFFFF;
    for &byte in bytes {
        crc = crc16_ccitt_add_byte(crc, byte);
    }
    [(crc >> 8) as u8, crc as u8]
}

fn crc16_ccitt_add_byte(mut crc: u16, mut byte: u8) -> u16 {
    for _ in 0..8 {
        let bit = byte & 0x80;
        let bit_test = (crc & 0x8000) ^ ((bit as u16) << 8);
        crc = crc.wrapping_shl(1);
        if bit_test != 0 {
            crc ^= 0x1021;
        }
        byte <<= 1;
    }
    crc
}

fn next_weak_byte(seed: &mut u32) -> u8 {
    let mut value = *seed;
    if value == 0 {
        value = 0xA5A5_1F3Du32;
    }
    value ^= value << 13;
    value ^= value >> 17;
    value ^= value << 5;
    *seed = value;
    value as u8
}

fn preserved_track_byte_offset(
    bit_offset_after_mark: usize,
    byte_phase: usize,
    pulse_bits_per_byte: usize,
) -> Option<usize> {
    bit_offset_after_mark
        .checked_sub(byte_phase)?
        .checked_div(pulse_bits_per_byte)
}

fn find_next_id_marker(track_bytes: &[u8], start: usize) -> Option<(usize, bool)> {
    for index in start..track_bytes.len() {
        if track_bytes[index] != 0xFE {
            continue;
        }
        if has_repeated_prefix(track_bytes, index, 0xA1, 3) {
            return Some((index, true));
        }
        if has_repeated_prefix(track_bytes, index, 0x00, 3) {
            return Some((index, false));
        }
    }
    None
}

fn find_next_data_mark(track_bytes: &[u8], start: usize, is_mfm: bool) -> Option<usize> {
    for index in start..track_bytes.len() {
        if !matches!(track_bytes[index], 0xFB | 0xF8) {
            continue;
        }
        let sync_byte = if is_mfm { 0xA1 } else { 0x00 };
        if has_repeated_prefix(track_bytes, index, sync_byte, 3) {
            return Some(index);
        }
    }
    None
}

fn has_repeated_prefix(track_bytes: &[u8], position: usize, byte: u8, count: usize) -> bool {
    position >= count
        && track_bytes[position - count..position]
            .iter()
            .copied()
            .all(|candidate| candidate == byte)
}

fn hfe_byte_flip(value: u8) -> u8 {
    value.reverse_bits()
}

fn decode_hfe_track_side(
    track_data: &[u8],
    side: usize,
    is_v3: bool,
) -> std::io::Result<HfePulseTrack> {
    let mut side_bytes = Vec::with_capacity(track_data.len().div_ceil(2));
    for block in track_data.chunks(512) {
        let start = side * 256;
        if start >= block.len() {
            continue;
        }
        let end = (start + 256).min(block.len());
        side_bytes.extend_from_slice(&block[start..end]);
    }

    let mut pulses = Vec::with_capacity(side_bytes.len().div_ceil(4));
    let mut current_word = 0u32;
    let mut bit_count = 0usize;
    let mut bit_length = 0usize;
    let mut weak_bits = Vec::with_capacity(side_bytes.len() * 8);
    let mut expect_bitrate = false;
    let mut expect_skip_bits = false;
    let mut skip_bits = 0u8;

    for &raw_byte in &side_bytes {
        let mut byte = hfe_byte_flip(raw_byte);
        let mut num_bits = 8u8;
        let mut weak_region = false;

        if expect_bitrate {
            expect_bitrate = false;
            continue;
        }
        if expect_skip_bits {
            expect_skip_bits = false;
            if byte == 0 || byte >= 8 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "HFE invalid skipbits value",
                ));
            }
            skip_bits = byte;
            continue;
        }
        if skip_bits != 0 {
            byte <<= 8 - skip_bits;
            num_bits = skip_bits;
            skip_bits = 0;
        } else if is_v3 && (byte & 0xF0) == 0xF0 {
            match byte {
                0xF0 | 0xF1 => continue,
                0xF2 => {
                    expect_bitrate = true;
                    continue;
                }
                0xF3 => {
                    expect_skip_bits = true;
                    continue;
                }
                0xF4 => {
                    byte = 0;
                    weak_region = true;
                }
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("unknown HFE v3 opcode {byte:#04x}"),
                    ));
                }
            }
        }

        for _ in 0..num_bits {
            current_word = (current_word << 1) | u32::from((byte & 0x80) != 0);
            bit_count += 1;
            bit_length += 1;
            weak_bits.push(weak_region);
            byte <<= 1;
            if bit_count == 32 {
                pulses.push(current_word);
                current_word = 0;
                bit_count = 0;
            }
        }
    }

    if bit_count != 0 {
        pulses.push(current_word << (32 - bit_count));
    }

    Ok(HfePulseTrack {
        pulses,
        bit_length,
        weak_bits,
    })
}

const FM_MARK_CLOCK_PATTERN: u8 = 0xC7;
const IBM_ID_MARK: u8 = 0xFE;
const IBM_DATA_MARK: u8 = 0xFB;
const IBM_DELETED_DATA_MARK: u8 = 0xF8;
const FM_MARKER_PREFIX: u64 = 0x8888_8888_0000_0000;
const TOP_32_OF_64: u64 = 0xFFFF_FFFF_0000_0000;
const MFM_SYNC_WORD: u16 = 0x4489;

struct PulseSectorPosition {
    is_mfm: bool,
    id_pos_bit_offset: usize,
    data_pos_bit_offset: Option<usize>,
    deleted_data_mark: bool,
}

fn pulse_bit_at(track: &HfePulseTrack, bit_index: usize) -> bool {
    if track.bit_length == 0 {
        return false;
    }
    let wrapped = bit_index % track.bit_length;
    let word = track.pulses[wrapped / 32];
    let shift = 31 - (wrapped % 32);
    ((word >> shift) & 1) != 0
}

fn weak_bit_at(track: &HfePulseTrack, bit_index: usize) -> bool {
    if track.bit_length == 0 {
        return false;
    }
    let wrapped = bit_index % track.bit_length;
    track.weak_bits.get(wrapped).copied().unwrap_or(false)
}

fn read_pulse_window(track: &HfePulseTrack, bit_offset: usize, bit_count: usize) -> u32 {
    let mut value = 0u32;
    for bit in 0..bit_count {
        value = (value << 1) | u32::from(pulse_bit_at(track, bit_offset + bit));
    }
    value
}

fn read_pulse_window_16(track: &HfePulseTrack, bit_offset: usize) -> u16 {
    (read_pulse_window(track, bit_offset, 16) & 0xFFFF) as u16
}

fn pulses_to_fm(mut pulses: u32) -> (u8, u8, bool) {
    let mut clocks = 0u8;
    let mut data = 0u8;
    let mut iffy_pulses = false;
    for _ in 0..8 {
        clocks <<= 1;
        data <<= 1;
        if (pulses & 0x8000_0000) != 0 {
            clocks |= 1;
        }
        if (pulses & 0x2000_0000) != 0 {
            data |= 1;
        }
        if (pulses & 0x5000_0000) != 0 {
            iffy_pulses = true;
        }
        pulses <<= 4;
    }
    (clocks, data, iffy_pulses)
}

fn pulses_to_mfm(mut pulses: u16) -> u8 {
    let mut byte = 0u8;
    for _ in 0..8 {
        byte <<= 1;
        if (pulses & 0xC000) == 0x4000 {
            byte |= 1;
        }
        pulses <<= 2;
    }
    byte
}

fn read_track_bytes(
    track: &HfePulseTrack,
    bit_offset: usize,
    is_mfm: bool,
    num_bytes: usize,
) -> (Vec<u8>, bool) {
    let pulse_bits_per_byte = if is_mfm { 16 } else { 32 };
    let mut bytes = Vec::with_capacity(num_bytes);
    let mut saw_iffy_pulses = false;
    for index in 0..num_bytes {
        let window = read_pulse_window(
            track,
            bit_offset + index * pulse_bits_per_byte,
            pulse_bits_per_byte,
        );
        let byte = if is_mfm {
            pulses_to_mfm((window & 0xFFFF) as u16)
        } else {
            let (_clocks, data, iffy) = pulses_to_fm(window);
            saw_iffy_pulses |= iffy;
            data
        };
        bytes.push(byte);
    }
    (bytes, saw_iffy_pulses)
}

fn decode_pulse_track_bytes(
    track: &HfePulseTrack,
    entries: &[ParsedSectorEntry],
    is_mfm: bool,
) -> DecodedTrackBytes {
    let pulse_bits_per_byte = if is_mfm { 16 } else { 32 };
    let byte_phase = infer_track_byte_phase(entries, pulse_bits_per_byte, track);
    let byte_count = track.bit_length / pulse_bits_per_byte;
    let mut bytes = Vec::with_capacity(byte_count);
    let mut weak_mask = Vec::with_capacity(byte_count);
    for index in 0..byte_count {
        let window_start = byte_phase + index * pulse_bits_per_byte;
        let window = read_pulse_window(track, window_start, pulse_bits_per_byte);
        let byte = if is_mfm {
            pulses_to_mfm((window & 0xFFFF) as u16)
        } else {
            let (_clocks, data, _iffy) = pulses_to_fm(window);
            data
        };
        bytes.push(byte);
        weak_mask.push((0..pulse_bits_per_byte).any(|bit| weak_bit_at(track, window_start + bit)));
    }
    DecodedTrackBytes {
        bytes,
        weak_mask,
        byte_phase,
    }
}

fn infer_track_byte_phase(
    entries: &[ParsedSectorEntry],
    pulse_bits_per_byte: usize,
    track: &HfePulseTrack,
) -> usize {
    (0..pulse_bits_per_byte)
        .max_by_key(|phase| phase_coherence_score(entries, *phase, pulse_bits_per_byte, track))
        .unwrap_or(0)
}

fn phase_coherence_score(
    entries: &[ParsedSectorEntry],
    byte_phase: usize,
    pulse_bits_per_byte: usize,
    track: &HfePulseTrack,
) -> usize {
    entries
        .iter()
        .map(|entry| {
            let id_mark_start = (entry.id_pos_bit_offset + track.bit_length - pulse_bits_per_byte)
                % track.bit_length;
            if id_mark_start % pulse_bits_per_byte != byte_phase {
                return 0;
            }
            let id_window = read_pulse_window(track, id_mark_start, pulse_bits_per_byte);
            let id_mark = if entry.is_mfm {
                pulses_to_mfm((id_window & 0xFFFF) as u16)
            } else {
                let (_clocks, data, _iffy) = pulses_to_fm(id_window);
                data
            };
            let data_mark_start = (entry.data_pos_bit_offset + track.bit_length
                - pulse_bits_per_byte)
                % track.bit_length;
            if data_mark_start % pulse_bits_per_byte != byte_phase {
                return 0;
            }
            let data_window = read_pulse_window(track, data_mark_start, pulse_bits_per_byte);
            let data_mark = if entry.is_mfm {
                pulses_to_mfm((data_window & 0xFFFF) as u16)
            } else {
                let (_clocks, data, _iffy) = pulses_to_fm(data_window);
                data
            };
            usize::from(id_mark == IBM_ID_MARK)
                + usize::from(
                    data_mark
                        == if entry.deleted_data_mark {
                            IBM_DELETED_DATA_MARK
                        } else {
                            IBM_DATA_MARK
                        },
                )
        })
        .sum()
}

fn parse_ibm_track_pulses(track: &HfePulseTrack) -> ParsedTrack {
    let mut positions = Vec::new();
    let mut mark_detector = 0u64;
    let mut pulse_index = 0usize;

    while pulse_index < track.bit_length {
        let bit = pulse_bit_at(track, pulse_index);
        mark_detector = (mark_detector << 1) | u64::from(bit);

        if (mark_detector & TOP_32_OF_64) == FM_MARKER_PREFIX {
            let (clocks, data, iffy_pulses) = pulses_to_fm(mark_detector as u32);
            if !iffy_pulses && clocks == FM_MARK_CLOCK_PATTERN {
                match data {
                    IBM_ID_MARK => {
                        positions.push(PulseSectorPosition {
                            is_mfm: false,
                            id_pos_bit_offset: pulse_index + 1,
                            data_pos_bit_offset: None,
                            deleted_data_mark: false,
                        });
                    }
                    IBM_DATA_MARK | IBM_DELETED_DATA_MARK => {
                        if let Some(last) = positions
                            .iter_mut()
                            .rev()
                            .find(|sector| sector.data_pos_bit_offset.is_none())
                        {
                            last.data_pos_bit_offset = Some(pulse_index + 1);
                            last.deleted_data_mark = data == IBM_DELETED_DATA_MARK;
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut sync_count = 0usize;
        while sync_count < 8
            && read_pulse_window_16(track, pulse_index + sync_count * 16) == MFM_SYNC_WORD
        {
            sync_count += 1;
        }
        if sync_count >= 3 {
            let marker = pulses_to_mfm(read_pulse_window_16(track, pulse_index + sync_count * 16));
            match marker {
                IBM_ID_MARK => {
                    positions.push(PulseSectorPosition {
                        is_mfm: true,
                        id_pos_bit_offset: pulse_index + (sync_count + 1) * 16,
                        data_pos_bit_offset: None,
                        deleted_data_mark: false,
                    });
                    pulse_index += (sync_count + 1) * 16;
                    continue;
                }
                IBM_DATA_MARK | IBM_DELETED_DATA_MARK => {
                    if let Some(last) = positions
                        .iter_mut()
                        .rev()
                        .find(|sector| sector.data_pos_bit_offset.is_none())
                    {
                        last.data_pos_bit_offset = Some(pulse_index + (sync_count + 1) * 16);
                        last.deleted_data_mark = marker == IBM_DELETED_DATA_MARK;
                        pulse_index += (sync_count + 1) * 16;
                        continue;
                    }
                }
                _ => {}
            }
        }

        pulse_index += 1;
    }

    let mut entries = Vec::with_capacity(positions.len());
    let mut saw_mfm = false;
    for sector in positions {
        let (header_bytes, _) = read_track_bytes(track, sector.id_pos_bit_offset, sector.is_mfm, 6);
        if header_bytes.len() < 6 {
            continue;
        }
        let header = SectorHeader {
            track: header_bytes[0],
            side: header_bytes[1],
            sector: header_bytes[2],
            size_code: header_bytes[3],
        };
        let expected_id_crc = if sector.is_mfm {
            crc16_ccitt_bytes(&[
                IBM_ID_MARK,
                header.track,
                header.side,
                header.sector,
                header.size_code,
            ])
        } else {
            crc16_ccitt_fm_bytes(&[
                IBM_ID_MARK,
                header.track,
                header.side,
                header.sector,
                header.size_code,
            ])
        };
        let bad_header_crc =
            header_bytes[4] != expected_id_crc[0] || header_bytes[5] != expected_id_crc[1];

        let Some(data_pos_bit_offset) = sector.data_pos_bit_offset else {
            continue;
        };
        let sector_len = sector_size_from_code(header.size_code);
        let (data_bytes, _) =
            read_track_bytes(track, data_pos_bit_offset, sector.is_mfm, sector_len + 2);
        if data_bytes.len() < sector_len + 2 {
            continue;
        }
        let data = data_bytes[..sector_len].to_vec();
        let expected_data_crc = if sector.is_mfm {
            crc16_ccitt_prefixed(
                if sector.deleted_data_mark {
                    IBM_DELETED_DATA_MARK
                } else {
                    IBM_DATA_MARK
                },
                &data,
            )
        } else {
            crc16_ccitt_fm_prefixed(
                if sector.deleted_data_mark {
                    IBM_DELETED_DATA_MARK
                } else {
                    IBM_DATA_MARK
                },
                &data,
            )
        };
        let bad_data_crc = data_bytes[sector_len] != expected_data_crc[0]
            || data_bytes[sector_len + 1] != expected_data_crc[1];

        saw_mfm |= sector.is_mfm;
        entries.push(ParsedSectorEntry {
            header,
            data,
            bad_header_crc,
            bad_data_crc,
            deleted_data_mark: sector.deleted_data_mark,
            is_mfm: sector.is_mfm,
            id_pos_bit_offset: sector.id_pos_bit_offset,
            data_pos_bit_offset,
        });
    }

    ParsedTrack {
        entries,
        double_density: saw_mfm,
        bit_length: track.bit_length,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DiscImage, HfePulseTrack, IBM_DATA_MARK, IBM_ID_MARK, MFM_SYNC_WORD, ParsedTrack, RawTrack,
        SectorFlags, SectorHeader, TrackRecord, crc16_ccitt_bytes, crc16_ccitt_fm_bytes,
        crc16_ccitt_fm_prefixed, sector_size_from_code,
    };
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

    fn fm_to_2us_pulses(mut clocks: u8, mut data: u8) -> u32 {
        let mut ret = 0u32;
        for _ in 0..8 {
            ret <<= 4;
            if (clocks & 0x80) != 0 {
                ret |= 0x04;
            }
            if (data & 0x80) != 0 {
                ret |= 0x01;
            }
            clocks <<= 1;
            data <<= 1;
        }
        ret
    }

    fn mfm_word_for_byte(mut prev_data_bit: bool, byte: u8) -> (u16, bool) {
        let mut word = 0u16;
        for bit_index in (0..8).rev() {
            let data_bit = ((byte >> bit_index) & 1) != 0;
            let clock_bit = !prev_data_bit && !data_bit;
            word = (word << 1) | u16::from(clock_bit);
            word = (word << 1) | u16::from(data_bit);
            prev_data_bit = data_bit;
        }
        (word, prev_data_bit)
    }

    fn mfm_track_with_single_sector() -> HfePulseTrack {
        let header = SectorHeader {
            track: 0x26,
            side: 0x05,
            sector: 0xF6,
            size_code: 0x00,
        };
        let mut data = vec![0u8; 128];
        data[..4].copy_from_slice(&[0xA9, 0x00, 0xA8, 0x99]);
        let id_crc = crc16_ccitt_bytes(&[
            IBM_ID_MARK,
            header.track,
            header.side,
            header.sector,
            header.size_code,
        ]);
        let data_crc = super::crc16_ccitt_prefixed(IBM_DATA_MARK, &data);

        let mut words = Vec::new();
        let mut prev_data_bit = false;

        for _ in 0..24 {
            let (word, next_prev) = mfm_word_for_byte(prev_data_bit, 0x4E);
            words.push(word);
            prev_data_bit = next_prev;
        }
        words.extend([MFM_SYNC_WORD, MFM_SYNC_WORD, MFM_SYNC_WORD]);
        let (id_mark_word, next_prev) = mfm_word_for_byte(true, IBM_ID_MARK);
        words.push(id_mark_word);
        prev_data_bit = next_prev;
        for byte in [
            header.track,
            header.side,
            header.sector,
            header.size_code,
            id_crc[0],
            id_crc[1],
        ] {
            let (word, next_prev) = mfm_word_for_byte(prev_data_bit, byte);
            words.push(word);
            prev_data_bit = next_prev;
        }
        for _ in 0..22 {
            let (word, next_prev) = mfm_word_for_byte(prev_data_bit, 0x4E);
            words.push(word);
            prev_data_bit = next_prev;
        }
        words.extend([MFM_SYNC_WORD, MFM_SYNC_WORD, MFM_SYNC_WORD]);
        let (data_mark_word, next_prev) = mfm_word_for_byte(true, IBM_DATA_MARK);
        words.push(data_mark_word);
        prev_data_bit = next_prev;
        for &byte in &data {
            let (word, next_prev) = mfm_word_for_byte(prev_data_bit, byte);
            words.push(word);
            prev_data_bit = next_prev;
        }
        for byte in [data_crc[0], data_crc[1]] {
            let (word, next_prev) = mfm_word_for_byte(prev_data_bit, byte);
            words.push(word);
            prev_data_bit = next_prev;
        }

        let bit_length = words.len() * 16;
        let mut pulses = Vec::new();
        for chunk in words.chunks(2) {
            let hi = u32::from(chunk[0]) << 16;
            let lo = chunk.get(1).copied().map(u32::from).unwrap_or(0);
            pulses.push(hi | lo);
        }
        HfePulseTrack {
            pulses,
            bit_length,
            weak_bits: vec![false; bit_length],
        }
    }

    fn make_minimal_fm_hfe() -> Vec<u8> {
        let header = SectorHeader {
            track: 0,
            side: 0,
            sector: 0,
            size_code: 1,
        };
        let mut sector = vec![0u8; 256];
        sector[0] = 0x12;
        sector[1] = 0x34;
        let id_crc = crc16_ccitt_fm_bytes(&[
            0xFE,
            header.track,
            header.side,
            header.sector,
            header.size_code,
        ]);
        let data_crc = crc16_ccitt_fm_prefixed(0xFB, &sector);

        let mut words = Vec::new();
        words.extend(std::iter::repeat_n(fm_to_2us_pulses(0xFF, 0xFF), 16));
        words.extend(std::iter::repeat_n(fm_to_2us_pulses(0xFF, 0x00), 6));
        words.push(fm_to_2us_pulses(0xC7, 0xFE));
        for byte in [header.track, header.side, header.sector, header.size_code] {
            words.push(fm_to_2us_pulses(0xFF, byte));
        }
        for byte in id_crc {
            words.push(fm_to_2us_pulses(0xFF, byte));
        }
        words.extend(std::iter::repeat_n(fm_to_2us_pulses(0xFF, 0xFF), 11));
        words.extend(std::iter::repeat_n(fm_to_2us_pulses(0xFF, 0x00), 6));
        words.push(fm_to_2us_pulses(0xC7, 0xFB));
        for &byte in &sector {
            words.push(fm_to_2us_pulses(0xFF, byte));
        }
        for byte in data_crc {
            words.push(fm_to_2us_pulses(0xFF, byte));
        }

        make_hfe_v1_from_pulse_words(&words, words.len() * 32)
    }

    fn make_hfe_v1_from_pulse_words(words: &[u32], bit_length: usize) -> Vec<u8> {
        let side_len = bit_length.div_ceil(8);
        let track_len = side_len * 2;
        let track_blocks = track_len.div_ceil(512).max(1);
        let mut hfe = vec![0xFFu8; 512 * (2 + track_blocks)];
        hfe[..8].copy_from_slice(b"HXCPICFE");
        hfe[8] = 0;
        hfe[9] = 1;
        hfe[10] = 1;
        hfe[11] = 2;
        hfe[18] = 1;
        hfe[19] = 0;

        let lut = 512usize;
        hfe[lut] = 2;
        hfe[lut + 1] = 0;
        hfe[lut + 2] = (track_len & 0xFF) as u8;
        hfe[lut + 3] = ((track_len >> 8) & 0xFF) as u8;

        let track_offset = 1024usize;
        for byte_index in 0..side_len {
            let mut byte = 0u8;
            for bit in 0..8 {
                let bit_index = byte_index * 8 + bit;
                byte <<= 1;
                if bit_index < bit_length {
                    let word = words[bit_index / 32];
                    let shift = 31 - (bit_index % 32);
                    byte |= ((word >> shift) & 1) as u8;
                }
            }
            let hfe_index = ((byte_index >> 8) << 9) + (byte_index & 0xFF);
            hfe[track_offset + hfe_index] = byte.reverse_bits();
        }

        hfe
    }

    fn make_minimal_fm_track_bytes(header: SectorHeader, data_byte: u8) -> Vec<u8> {
        let sector = vec![data_byte; sector_size_from_code(header.size_code)];
        let id_crc = crc16_ccitt_fm_bytes(&[
            0xFE,
            header.track,
            header.side,
            header.sector,
            header.size_code,
        ]);
        let data_crc = crc16_ccitt_fm_prefixed(0xFB, &sector);
        let mut track = Vec::new();
        track.extend(std::iter::repeat_n(0x00, 6));
        track.push(0xFE);
        track.extend([header.track, header.side, header.sector, header.size_code]);
        track.extend(id_crc);
        track.extend(std::iter::repeat_n(0x4E, 8));
        track.extend(std::iter::repeat_n(0x00, 6));
        track.push(0xFB);
        track.extend_from_slice(&sector);
        track.extend(data_crc);
        track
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
            formatted_tracks: vec![None; tracks * sides],
            formatted_track_weak_masks: vec![None; tracks * sides],
            formatted_track_byte_phases: vec![0; tracks * sides],
            raw_tracks: vec![None; tracks * sides],
            sector_headers: (0..tracks)
                .flat_map(|track| {
                    (0..sides).flat_map(move |side| {
                        (0..spt).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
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
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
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
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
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
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };

        assert!(disc.mark_sector_header_crc_error(0, 0, 3));
        assert!(disc.mark_sector_data_crc_error(1, 0, 4));
        assert!(disc.sector_has_header_crc_error(0, 0, 3));
        assert!(!disc.sector_has_header_crc_error(0, 0, 4));
        assert!(disc.sector_has_data_crc_error(1, 0, 4));
        assert!(!disc.sector_has_data_crc_error(1, 0, 3));
    }

    #[test]
    fn deleted_data_mark_is_addressable_per_sector() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };

        assert!(disc.mark_sector_deleted_data_mark(2, 0, 5));
        assert!(disc.sector_has_deleted_data_mark(2, 0, 5));
        assert!(!disc.sector_has_deleted_data_mark(2, 0, 4));
    }

    #[test]
    fn inferred_track_step_does_not_double_80_track_images() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };

        for track in (0..80).step_by(2) {
            disc.raw_tracks[track] = Some(RawTrack {
                bit_length: 100_000,
                records: vec![TrackRecord {
                    physical_sector: 0,
                    header: SectorHeader {
                        track: (track / 2) as u8,
                        side: 0,
                        sector: 0,
                        size_code: 1,
                    },
                    data_len: 256,
                    bad_header_crc: false,
                    bad_data_crc: false,
                    deleted_data_mark: false,
                    is_mfm: false,
                    id_pos_bit_offset: 0,
                    data_pos_bit_offset: 256,
                }],
            });
        }

        assert_eq!(disc.inferred_track_step(), 1);
    }

    #[test]
    fn load_reads_sector_metadata_from_sidecar() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 1,
      "side": 0,
      "sector": 2,
      "header_track": 9,
      "header_side": 0,
      "header_sector": 8,
      "bad_header_crc": true
    },
    {
      "track": 3,
      "side": 0,
      "sector": 4,
      "header_sector": 7,
      "bad_data_crc": true,
      "deleted_data_mark": true
    }
  ]
}"#,
        )
        .expect("write metadata");

        let disc = DiscImage::load(&path).expect("load disc with metadata");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        assert!(disc.sector_has_header_crc_error(1, 0, 2));
        assert!(disc.sector_has_data_crc_error(3, 0, 4));
        assert!(disc.sector_has_deleted_data_mark(3, 0, 4));
        assert!(!disc.sector_has_deleted_data_mark(1, 0, 2));
        assert_eq!(
            disc.sector_header(1, 0, 2),
            Some(SectorHeader {
                track: 9,
                side: 0,
                sector: 8,
                size_code: 1,
            })
        );
        assert_eq!(disc.find_sector_by_header(3, 0, 7), Some(4));
    }

    #[test]
    fn read_sector_by_header_uses_logical_sector_id_from_sidecar() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        let mut data = vec![0u8; 204_800];
        data[3 * 256] = 0x5A;
        fs::write(&path, data).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 0,
      "side": 0,
      "sector": 3,
      "header_sector": 9
    }
  ]
}"#,
        )
        .expect("write metadata");

        let disc = DiscImage::load(&path).expect("load disc with remapped header");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        assert_eq!(disc.find_sector_by_header(0, 0, 9), Some(3));
        assert_eq!(disc.read_sector_by_header(0, 0, 9).unwrap()[0], 0x5A);
    }

    #[test]
    fn load_reads_formatted_track_metadata_from_sidecar() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "formatted_tracks": [
    {
      "track": 2,
      "side": 0,
      "bytes_hex": "FE 01 02 03"
    }
  ]
}"#,
        )
        .expect("write metadata");

        let disc = DiscImage::load(&path).expect("load disc with formatted track metadata");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        assert_eq!(
            disc.formatted_track_data(2, 0),
            Some(vec![0xFE, 0x01, 0x02, 0x03])
        );
    }

    #[test]
    fn load_hfe_populates_formatted_track_and_sector_data() {
        let path = make_temp_path(".hfe");
        let hfe = make_minimal_fm_hfe();
        fs::write(&path, hfe).expect("write temp hfe");

        let disc = DiscImage::load(&path).expect("load hfe");
        fs::remove_file(&path).ok();

        let formatted_track = disc
            .formatted_track_data(0, 0)
            .expect("formatted track from hfe");
        assert!(!formatted_track.is_empty());
        assert!(formatted_track.contains(&0xFE));
        assert!(formatted_track.contains(&0xFB));
        let sector = disc.read_sector_by_header(0, 0, 0).expect("parsed sector");
        assert_eq!(sector[0], 0x12);
        assert_eq!(sector[1], 0x34);
        assert!(!disc.is_double_density());
    }

    #[test]
    fn ingest_formatted_fm_track_uses_fm_crc_rules() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };
        let track = make_minimal_fm_track_bytes(
            SectorHeader {
                track: 0,
                side: 0,
                sector: 0,
                size_code: 1,
            },
            0xA5,
        );
        assert!(disc.ingest_formatted_track_data(0, 0, &track));
        assert!(!disc.sector_has_header_crc_error(0, 0, 0));
        assert!(!disc.sector_has_data_crc_error(0, 0, 0));
        assert_eq!(disc.read_sector(0, 0, 0).unwrap()[0], 0xA5);
    }

    #[test]
    fn ingest_formatted_track_ignores_stray_data_mark_without_sync_context() {
        let mut disc = DiscImage {
            data: vec![0u8; 204_800],
            tracks: 80,
            sectors: 10,
            sec_sz: 256,
            sides: 1,
            double_density: false,
            write_protected: false,
            formatted_tracks: vec![None; 80],
            formatted_track_weak_masks: vec![None; 80],
            formatted_track_byte_phases: vec![0; 80],
            raw_tracks: vec![None; 80],
            sector_headers: (0..80)
                .flat_map(|track| {
                    (0..1).flat_map(move |side| {
                        (0..10).map(move |sector| SectorHeader {
                            track: track as u8,
                            side: side as u8,
                            sector: sector as u8,
                            size_code: 1,
                        })
                    })
                })
                .collect(),
            sector_flags: vec![SectorFlags::default(); 80 * 10],
        };
        let mut track = make_minimal_fm_track_bytes(
            SectorHeader {
                track: 0,
                side: 0,
                sector: 0,
                size_code: 1,
            },
            0x3C,
        );
        let id_crc_end = 6 + 1 + 4 + 2;
        track[id_crc_end + 2] = 0xFB;

        assert!(disc.ingest_formatted_track_data(0, 0, &track));
        let sector = disc.read_sector(0, 0, 0).expect("sector parsed");
        assert_eq!(sector[0], 0x3C);
        assert!(!disc.sector_has_data_crc_error(0, 0, 0));
    }

    #[test]
    fn hfe_rand_opcode_marks_weak_bytes_for_read_track() {
        let path = make_temp_path(".hfe");
        let mut hfe = make_minimal_fm_hfe();
        hfe[..8].copy_from_slice(b"HXCHFEV3");
        for byte in &mut hfe[1024..] {
            if *byte == 0xFF {
                *byte = 0x0F;
            }
        }
        hfe[1024] = 0x2F;
        fs::write(&path, hfe).expect("write temp hfe");

        let disc = DiscImage::load(&path).expect("load hfe");
        fs::remove_file(&path).ok();

        let mut seed = 1u32;
        let first = disc
            .formatted_track_data_for_read(0, 0, &mut seed)
            .expect("weak track first read");
        let second = disc
            .formatted_track_data_for_read(0, 0, &mut seed)
            .expect("weak track second read");
        assert_ne!(first, second);
    }

    #[test]
    fn write_sector_preserves_formatted_track_layout_for_hfe_media() {
        let path = make_temp_path(".hfe");
        let hfe = make_minimal_fm_hfe();
        fs::write(&path, hfe).expect("write temp hfe");

        let mut disc = DiscImage::load(&path).expect("load hfe");
        fs::remove_file(&path).ok();

        let before = disc
            .formatted_track_data(0, 0)
            .expect("formatted track before write");
        let mut sector = vec![0u8; 256];
        sector[0] = 0xDE;
        sector[1] = 0xAD;
        assert!(disc.write_sector(0, 0, 0, &sector));

        let after = disc
            .formatted_track_data(0, 0)
            .expect("formatted track after write");
        let data_mark_pos = after
            .iter()
            .position(|&byte| byte == 0xFB)
            .expect("data mark");
        assert_eq!(
            before.iter().position(|&byte| byte == 0xFE),
            after.iter().position(|&byte| byte == 0xFE)
        );
        assert_eq!(after[data_mark_pos + 1], 0xDE);
        assert_eq!(after[data_mark_pos + 2], 0xAD);
        assert!(disc.track_records(0, 0).is_some());
    }

    /// Diagnostic test: load Elite.hfe (from the jsbeeb sibling repo) and verify
    /// that all tracks decode with correct sector counts and no spurious CRC errors.
    /// Run with:  HFE_DISC=../jsbeeb/public/discs/elite.hfe cargo test elite_hfe -- --ignored --nocapture
    #[test]
    #[ignore]
    fn elite_hfe_sectors_decode_correctly() {
        let path = std::env::var("HFE_DISC")
            .unwrap_or_else(|_| "../jsbeeb/public/discs/elite.hfe".to_owned());
        let disc = DiscImage::load(std::path::Path::new(&path))
            .unwrap_or_else(|e| panic!("failed to load {path}: {e}"));

        println!(
            "tracks={} sides={} sectors={} sec_sz={} dd={}",
            disc.tracks, disc.sides, disc.sectors, disc.sec_sz, disc.double_density
        );

        let mut total_sectors = 0usize;
        let mut bad_header_crcs = 0usize;
        let mut bad_data_crcs = 0usize;
        let mut missing_data_marks = 0usize;

        for track in 0..disc.tracks {
            for side in 0..disc.sides {
                let Some(records) = disc.track_records(track, side) else {
                    println!("  track={track} side={side}  NO raw_track records");
                    continue;
                };
                for record in records {
                    total_sectors += 1;
                    if record.bad_header_crc {
                        bad_header_crcs += 1;
                        println!(
                            "  BAD HDR CRC  track={track} side={side} hdr={:?}",
                            record.header
                        );
                    }
                    if record.bad_data_crc {
                        bad_data_crcs += 1;
                        println!(
                            "  BAD DATA CRC track={track} side={side} hdr={:?}",
                            record.header
                        );
                    }
                    if record.data_pos_bit_offset == 0 {
                        missing_data_marks += 1;
                        println!(
                            "  NO DATA MARK track={track} side={side} hdr={:?}",
                            record.header
                        );
                    }
                }
                let bit_len = disc.track_bit_length(track, side).unwrap_or(0);
                let dd = disc
                    .track_is_double_density(track, side)
                    .map(|v| if v { "DD" } else { "SD" })
                    .unwrap_or("?");
                if records.len() != 10 {
                    println!(
                        "  WRONG SECTOR COUNT track={track} side={side} sectors={} bit_len={bit_len} {dd}",
                        records.len()
                    );
                }
            }
        }

        println!(
            "\nTotals: sectors={total_sectors} bad_hdr_crc={bad_header_crcs} bad_data_crc={bad_data_crcs} missing_data_mark={missing_data_marks}"
        );

        assert_eq!(bad_header_crcs, 0, "no sectors should have bad header CRC");
        assert_eq!(bad_data_crcs, 0, "no sectors should have bad data CRC");
        assert_eq!(
            missing_data_marks, 0,
            "no sectors should be missing a data mark"
        );
        assert!(
            total_sectors > 0,
            "at least one sector should have been parsed"
        );
    }

    #[test]
    fn parse_ibm_track_pulses_finds_mfm_sector_from_sync_words() {
        let track = mfm_track_with_single_sector();
        let ParsedTrack { entries, .. } = super::parse_ibm_track_pulses(&track);
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert!(entry.is_mfm);
        assert_eq!(entry.header.track, 0x26);
        assert_eq!(entry.header.side, 0x05);
        assert_eq!(entry.header.sector, 0xF6);
        assert_eq!(entry.data[..4], [0xA9, 0x00, 0xA8, 0x99]);
        assert!(!entry.bad_header_crc);
        assert!(!entry.bad_data_crc);
    }
}
