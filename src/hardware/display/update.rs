use crate::display::{DisplayFrame, DisplayInterpretation};
use std::sync::Arc;

#[derive(Clone)]
pub struct ScanlineSpan {
    pub y: usize,
    pub x: usize,
    pub width: usize,
    pub pixels: Arc<[u8]>,
}

pub struct ScanlineBatch {
    spans: Vec<ScanlineSpan>,
}

impl ScanlineBatch {
    pub fn new(spans: Vec<ScanlineSpan>) -> Self {
        Self { spans }
    }

    pub fn spans(&self) -> &[ScanlineSpan] {
        &self.spans
    }

    pub fn into_spans(self) -> Vec<ScanlineSpan> {
        self.spans
    }
}

pub enum DisplayStreamEvent {
    InterpretationChanged(DisplayInterpretation),
    Frame(DisplayFrame),
    ScanlineBatch {
        sequence: u64,
        raster_ms: f32,
        crt_blur_ms: f32,
        interpretation: DisplayInterpretation,
        batch: ScanlineBatch,
    },
    Clear,
    Shutdown,
}

pub enum DisplayProducerOutput {
    Frame(DisplayFrame),
    ScanlineBatches {
        sequence: u64,
        raster_ms: f32,
        crt_blur_ms: f32,
        interpretation: DisplayInterpretation,
        batches: Vec<ScanlineBatch>,
    },
}

impl DisplayStreamEvent {
    pub fn sequence(&self) -> Option<u64> {
        match self {
            Self::InterpretationChanged(_) => None,
            Self::Frame(frame) => Some(frame.sequence),
            Self::ScanlineBatch { sequence, .. } => Some(*sequence),
            Self::Clear | Self::Shutdown => None,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::InterpretationChanged(_) => "interpretation_changed",
            Self::Frame(_) => "frame",
            Self::ScanlineBatch { .. } => "scanline_batch",
            Self::Clear => "clear",
            Self::Shutdown => "shutdown",
        }
    }
}

pub fn batch_scanline_spans(
    spans: Vec<ScanlineSpan>,
    max_spans_per_batch: usize,
) -> Vec<ScanlineBatch> {
    let max_spans_per_batch = max_spans_per_batch.max(1);
    let mut batches = Vec::new();
    let mut current_batch = Vec::with_capacity(max_spans_per_batch);
    let mut previous_y = None;

    for span in spans {
        let starts_new_scanline_group = previous_y.is_some_and(|y| span.y != y + 1);
        if !current_batch.is_empty()
            && (current_batch.len() >= max_spans_per_batch || starts_new_scanline_group)
        {
            batches.push(ScanlineBatch::new(current_batch));
            current_batch = Vec::with_capacity(max_spans_per_batch);
        }

        previous_y = Some(span.y);
        current_batch.push(span);
    }

    if !current_batch.is_empty() {
        batches.push(ScanlineBatch::new(current_batch));
    }

    batches
}

pub fn diff_scanline_spans(
    previous: &[u8],
    current: &[u8],
    width: usize,
    height: usize,
) -> Vec<ScanlineSpan> {
    let row_bytes = width.saturating_mul(4);
    if row_bytes == 0 || height == 0 {
        return Vec::new();
    }

    let max_rows = previous.len().min(current.len()) / row_bytes;
    let rows = height.min(max_rows);
    let mut spans = Vec::new();

    for y in 0..rows {
        let row_start = y * row_bytes;
        let row_end = row_start + row_bytes;
        let prev_row = &previous[row_start..row_end];
        let current_row = &current[row_start..row_end];

        let Some(first_byte) = prev_row
            .iter()
            .zip(current_row.iter())
            .position(|(previous, current)| previous != current)
        else {
            continue;
        };

        let Some(last_byte) = prev_row
            .iter()
            .zip(current_row.iter())
            .rposition(|(previous, current)| previous != current)
        else {
            continue;
        };

        let start_pixel = first_byte / 4;
        let end_pixel = last_byte / 4 + 1;
        let span_start = start_pixel * 4;
        let span_end = end_pixel * 4;
        spans.push(ScanlineSpan {
            y,
            x: start_pixel,
            width: end_pixel - start_pixel,
            pixels: Arc::<[u8]>::from(current_row[span_start..span_end].to_vec()),
        });
    }

    spans
}

pub fn frame_to_scanline_spans(frame: &[u8], width: usize, height: usize) -> Vec<ScanlineSpan> {
    let row_bytes = width.saturating_mul(4);
    if row_bytes == 0 || height == 0 {
        return Vec::new();
    }

    let rows = height.min(frame.len() / row_bytes);
    let mut spans = Vec::with_capacity(rows);
    for y in 0..rows {
        let row_start = y * row_bytes;
        let row_end = row_start + row_bytes;
        spans.push(ScanlineSpan {
            y,
            x: 0,
            width,
            pixels: Arc::<[u8]>::from(frame[row_start..row_end].to_vec()),
        });
    }
    spans
}

pub fn expand_scanline_spans(
    frame: &[u8],
    spans: &[ScanlineSpan],
    width: usize,
    height: usize,
    horizontal_radius: usize,
) -> Vec<ScanlineSpan> {
    let row_bytes = width.saturating_mul(4);
    if row_bytes == 0 || height == 0 {
        return Vec::new();
    }

    let max_rows = height.min(frame.len() / row_bytes);
    let mut bounds_by_row = vec![None::<(usize, usize)>; max_rows];

    for span in spans {
        if span.y >= max_rows || span.width == 0 || span.x >= width {
            continue;
        }

        let start = span.x.saturating_sub(horizontal_radius);
        let end = span
            .x
            .saturating_add(span.width)
            .saturating_add(horizontal_radius)
            .min(width);
        if start >= end {
            continue;
        }

        match &mut bounds_by_row[span.y] {
            Some((existing_start, existing_end)) => {
                *existing_start = (*existing_start).min(start);
                *existing_end = (*existing_end).max(end);
            }
            None => bounds_by_row[span.y] = Some((start, end)),
        }
    }

    bounds_by_row
        .into_iter()
        .enumerate()
        .filter_map(|(y, bounds)| {
            let (start, end) = bounds?;
            let row_start = y * row_bytes + start * 4;
            let row_end = y * row_bytes + end * 4;
            Some(ScanlineSpan {
                y,
                x: start,
                width: end - start,
                pixels: Arc::<[u8]>::from(frame[row_start..row_end].to_vec()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ScanlineSpan, batch_scanline_spans, diff_scanline_spans, expand_scanline_spans,
        frame_to_scanline_spans,
    };
    use std::sync::Arc;

    #[test]
    fn diff_scanline_spans_returns_only_changed_range_per_row() {
        let width = 4usize;
        let height = 2usize;
        let previous = vec![0u8; width * height * 4];
        let mut current = previous.clone();

        let row_start = width * 4;
        current[row_start + 4..row_start + 12]
            .copy_from_slice(&[0x10, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF]);

        let spans = diff_scanline_spans(&previous, &current, width, height);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].y, 1);
        assert_eq!(spans[0].x, 1);
        assert_eq!(spans[0].width, 2);
        assert_eq!(
            spans[0].pixels.as_ref(),
            &[0x10, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF]
        );
    }

    #[test]
    fn frame_to_scanline_spans_emits_full_width_rows() {
        let frame = vec![
            1, 2, 3, 0xFF, 4, 5, 6, 0xFF, 7, 8, 9, 0xFF, 10, 11, 12, 0xFF,
        ];

        let spans = frame_to_scanline_spans(&frame, 2, 2);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].y, 0);
        assert_eq!(spans[0].x, 0);
        assert_eq!(spans[0].width, 2);
        assert_eq!(spans[0].pixels.as_ref(), &frame[0..8]);
        assert_eq!(spans[1].y, 1);
        assert_eq!(spans[1].pixels.as_ref(), &frame[8..16]);
    }

    #[test]
    fn expand_scanline_spans_grows_and_merges_rows() {
        let width = 6usize;
        let height = 2usize;
        let frame = vec![
            0, 1, 2, 0xFF, 3, 4, 5, 0xFF, 6, 7, 8, 0xFF, 9, 10, 11, 0xFF, 12, 13, 14, 0xFF, 15, 16,
            17, 0xFF, 18, 19, 20, 0xFF, 21, 22, 23, 0xFF, 24, 25, 26, 0xFF, 27, 28, 29, 0xFF, 30,
            31, 32, 0xFF, 33, 34, 35, 0xFF,
        ];
        let spans = vec![
            ScanlineSpan {
                y: 1,
                x: 1,
                width: 1,
                pixels: Arc::<[u8]>::from(vec![0, 0, 0, 0xFF]),
            },
            ScanlineSpan {
                y: 1,
                x: 3,
                width: 1,
                pixels: Arc::<[u8]>::from(vec![0, 0, 0, 0xFF]),
            },
        ];

        let expanded = expand_scanline_spans(&frame, &spans, width, height, 1);
        assert_eq!(expanded.len(), 1);
        assert_eq!(expanded[0].y, 1);
        assert_eq!(expanded[0].x, 0);
        assert_eq!(expanded[0].width, 5);
        assert_eq!(expanded[0].pixels.as_ref(), &frame[24..44]);
    }

    #[test]
    fn batch_scanline_spans_keeps_contiguous_rows_together() {
        let batches = batch_scanline_spans(
            vec![
                ScanlineSpan {
                    y: 0,
                    x: 0,
                    width: 1,
                    pixels: Arc::<[u8]>::from(vec![1, 2, 3, 0xFF]),
                },
                ScanlineSpan {
                    y: 1,
                    x: 0,
                    width: 1,
                    pixels: Arc::<[u8]>::from(vec![4, 5, 6, 0xFF]),
                },
                ScanlineSpan {
                    y: 4,
                    x: 0,
                    width: 1,
                    pixels: Arc::<[u8]>::from(vec![7, 8, 9, 0xFF]),
                },
            ],
            2,
        );

        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].spans().len(), 2);
        assert_eq!(batches[0].spans()[0].y, 0);
        assert_eq!(batches[0].spans()[1].y, 1);
        assert_eq!(batches[1].spans().len(), 1);
        assert_eq!(batches[1].spans()[0].y, 4);
    }
}
