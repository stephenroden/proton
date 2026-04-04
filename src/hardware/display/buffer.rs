use crate::display::{
    DisplayInterpretation, DisplayProducerOutput, DisplayStreamEvent, ScanlineBatch, ScanlineSpan,
    batch_scanline_spans,
};
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

pub struct DisplayUpdateBatch {
    events: Vec<DisplayStreamEvent>,
}

impl DisplayUpdateBatch {
    pub fn new(events: Vec<DisplayStreamEvent>) -> Self {
        Self { events }
    }

    pub fn single(event: DisplayStreamEvent) -> Self {
        Self {
            events: vec![event],
        }
    }

    pub fn with_interpretation_change(
        interpretation: DisplayInterpretation,
        event: DisplayStreamEvent,
    ) -> Self {
        Self {
            events: vec![
                DisplayStreamEvent::InterpretationChanged(interpretation),
                event,
            ],
        }
    }

    pub fn events(&self) -> &[DisplayStreamEvent] {
        &self.events
    }

    pub fn into_events(self) -> Vec<DisplayStreamEvent> {
        self.events
    }

    pub fn from_scanline_batch(
        sequence: u64,
        raster_ms: f32,
        crt_blur_ms: f32,
        interpretation: DisplayInterpretation,
        batch: ScanlineBatch,
    ) -> Self {
        Self::new(vec![DisplayStreamEvent::ScanlineBatch {
            sequence,
            raster_ms,
            crt_blur_ms,
            interpretation,
            batch,
        }])
    }

    pub fn from_scanline_spans(
        sequence: u64,
        raster_ms: f32,
        crt_blur_ms: f32,
        interpretation: DisplayInterpretation,
        spans: Vec<ScanlineSpan>,
        max_updates_per_batch: usize,
    ) -> Vec<Self> {
        batch_scanline_spans(spans, max_updates_per_batch)
            .into_iter()
            .map(|batch| {
                Self::from_scanline_batch(sequence, raster_ms, crt_blur_ms, interpretation, batch)
            })
            .collect()
    }

    pub fn from_scanline_batches(
        sequence: u64,
        raster_ms: f32,
        crt_blur_ms: f32,
        interpretation: DisplayInterpretation,
        batches: Vec<ScanlineBatch>,
    ) -> Self {
        Self::new(
            batches
                .into_iter()
                .map(|batch| DisplayStreamEvent::ScanlineBatch {
                    sequence,
                    raster_ms,
                    crt_blur_ms,
                    interpretation,
                    batch,
                })
                .collect(),
        )
    }

    pub fn from_producer_output(output: DisplayProducerOutput) -> Vec<Self> {
        match output {
            DisplayProducerOutput::Frame(frame) => vec![Self::with_interpretation_change(
                frame.interpretation,
                DisplayStreamEvent::Frame(frame),
            )],
            DisplayProducerOutput::ScanlineBatches {
                sequence,
                raster_ms,
                crt_blur_ms,
                interpretation,
                batches,
            } => vec![Self::from_scanline_batches(
                sequence,
                raster_ms,
                crt_blur_ms,
                interpretation,
                batches,
            )],
        }
    }
}

struct DisplayUpdateQueueState {
    queue: VecDeque<DisplayUpdateBatch>,
}

pub struct DisplayUpdateBuffer {
    capacity: usize,
    inner: Mutex<DisplayUpdateQueueState>,
    ready: Condvar,
}

impl DisplayUpdateBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Mutex::new(DisplayUpdateQueueState {
                queue: VecDeque::new(),
            }),
            ready: Condvar::new(),
        }
    }

    pub fn publish(&self, event: DisplayStreamEvent) -> bool {
        self.publish_batch(DisplayUpdateBatch::single(event))
    }

    pub fn publish_batch(&self, batch: DisplayUpdateBatch) -> bool {
        if let Ok(mut state) = self.inner.lock() {
            let replaced = if state.queue.len() >= self.capacity {
                state.queue.pop_front();
                true
            } else {
                false
            };
            state.queue.push_back(batch);
            self.ready.notify_one();
            return replaced;
        }
        false
    }

    pub fn wait_for_batch(&self) -> DisplayUpdateBatch {
        let mut state = self
            .inner
            .lock()
            .expect("display update buffer mutex should not be poisoned");
        loop {
            if let Some(batch) = state.queue.pop_front() {
                return batch;
            }
            state = self
                .ready
                .wait(state)
                .expect("display update buffer condvar wait should succeed");
        }
    }

    pub fn clear(&self) {
        if let Ok(mut state) = self.inner.lock() {
            state.queue.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayUpdateBatch, DisplayUpdateBuffer};
    use crate::display::{
        DisplayFrame, DisplayInterpretation, DisplayProducerOutput, DisplayStreamEvent,
        ScanlineBatch, ScanlineSpan,
    };
    use std::sync::Arc;

    fn test_interpretation() -> DisplayInterpretation {
        DisplayInterpretation {
            ula_control: 0x9C,
            h_displayed: 80,
            v_displayed: 25,
            scanlines_per_row: 8,
            bitmap_screen_len: 0x4000,
        }
    }

    #[test]
    fn display_update_buffer_replaces_oldest_batch_when_full() {
        let buffer = DisplayUpdateBuffer::new(2);

        assert!(!buffer.publish(DisplayStreamEvent::Clear));
        assert!(!buffer.publish(DisplayStreamEvent::Frame(DisplayFrame {
            sequence: 2,
            pixels: Arc::<[u8]>::from(vec![1, 2, 3, 4]),
            raster_ms: 1.0,
            crt_blur_ms: 0.0,
            interpretation: test_interpretation(),
        })));
        assert!(buffer.publish(DisplayStreamEvent::Frame(DisplayFrame {
            sequence: 3,
            pixels: Arc::<[u8]>::from(vec![5, 6, 7, 8]),
            raster_ms: 1.5,
            crt_blur_ms: 0.0,
            interpretation: test_interpretation(),
        })));

        match buffer
            .wait_for_batch()
            .into_events()
            .pop()
            .expect("batch should contain event")
        {
            DisplayStreamEvent::Frame(frame) => assert_eq!(frame.sequence, 2),
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }

        match buffer
            .wait_for_batch()
            .into_events()
            .pop()
            .expect("batch should contain event")
        {
            DisplayStreamEvent::Frame(frame) => assert_eq!(frame.sequence, 3),
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
    }

    #[test]
    fn display_update_buffer_preserves_batch_contents() {
        let buffer = DisplayUpdateBuffer::new(2);
        let batch = DisplayUpdateBatch::new(vec![
            DisplayStreamEvent::Clear,
            DisplayStreamEvent::Frame(DisplayFrame {
                sequence: 7,
                pixels: Arc::<[u8]>::from(vec![9, 8, 7, 6]),
                raster_ms: 2.0,
                crt_blur_ms: 0.0,
                interpretation: test_interpretation(),
            }),
        ]);

        assert!(!buffer.publish_batch(batch));
        let batch = buffer.wait_for_batch();
        assert_eq!(batch.events().len(), 2);
        assert!(matches!(batch.events()[0], DisplayStreamEvent::Clear));
        match &batch.events()[1] {
            DisplayStreamEvent::Frame(frame) => assert_eq!(frame.sequence, 7),
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
    }

    #[test]
    fn display_update_buffer_preserves_scanline_span_batches() {
        let buffer = DisplayUpdateBuffer::new(2);
        let batch = DisplayUpdateBatch::new(vec![
            DisplayStreamEvent::ScanlineBatch {
                sequence: 11,
                raster_ms: 1.25,
                crt_blur_ms: 0.0,
                interpretation: test_interpretation(),
                batch: ScanlineBatch::new(vec![ScanlineSpan {
                    y: 3,
                    x: 4,
                    width: 2,
                    pixels: Arc::<[u8]>::from(vec![1, 2, 3, 0xFF, 4, 5, 6, 0xFF]),
                }]),
            },
            DisplayStreamEvent::ScanlineBatch {
                sequence: 11,
                raster_ms: 1.25,
                crt_blur_ms: 0.0,
                interpretation: test_interpretation(),
                batch: ScanlineBatch::new(vec![ScanlineSpan {
                    y: 4,
                    x: 1,
                    width: 1,
                    pixels: Arc::<[u8]>::from(vec![7, 8, 9, 0xFF]),
                }]),
            },
        ]);

        assert!(!buffer.publish_batch(batch));
        let batch = buffer.wait_for_batch();
        assert_eq!(batch.events().len(), 2);
        match &batch.events()[0] {
            DisplayStreamEvent::ScanlineBatch {
                sequence,
                batch,
                interpretation,
                ..
            } => {
                assert_eq!(*sequence, 11);
                assert_eq!(*interpretation, test_interpretation());
                assert_eq!(batch.spans().len(), 1);
                assert_eq!(batch.spans()[0].y, 3);
                assert_eq!(batch.spans()[0].x, 4);
            }
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
        match &batch.events()[1] {
            DisplayStreamEvent::ScanlineBatch {
                sequence,
                batch,
                interpretation,
                ..
            } => {
                assert_eq!(*sequence, 11);
                assert_eq!(*interpretation, test_interpretation());
                assert_eq!(batch.spans().len(), 1);
                assert_eq!(batch.spans()[0].y, 4);
                assert_eq!(batch.spans()[0].x, 1);
            }
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
    }

    #[test]
    fn scanline_spans_split_into_ordered_batches() {
        let batches = DisplayUpdateBatch::from_scanline_spans(
            11,
            1.25,
            0.0,
            test_interpretation(),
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
        assert_eq!(batches[0].events().len(), 1);
        assert_eq!(batches[1].events().len(), 1);

        match &batches[0].events()[0] {
            DisplayStreamEvent::ScanlineBatch { batch, .. } => {
                assert_eq!(batch.spans().len(), 2);
                assert_eq!(batch.spans()[0].y, 0);
                assert_eq!(batch.spans()[1].y, 1);
            }
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
        match &batches[1].events()[0] {
            DisplayStreamEvent::ScanlineBatch { batch, .. } => {
                assert_eq!(batch.spans()[0].y, 4)
            }
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
    }

    #[test]
    fn scanline_batches_flatten_into_one_ordered_display_batch() {
        let batch = DisplayUpdateBatch::from_scanline_batches(
            12,
            2.5,
            0.0,
            test_interpretation(),
            vec![
                ScanlineBatch::new(vec![ScanlineSpan {
                    y: 1,
                    x: 0,
                    width: 1,
                    pixels: Arc::<[u8]>::from(vec![1, 2, 3, 0xFF]),
                }]),
                ScanlineBatch::new(vec![ScanlineSpan {
                    y: 4,
                    x: 2,
                    width: 1,
                    pixels: Arc::<[u8]>::from(vec![4, 5, 6, 0xFF]),
                }]),
            ],
        );

        assert_eq!(batch.events().len(), 2);
        match &batch.events()[0] {
            DisplayStreamEvent::ScanlineBatch {
                sequence,
                interpretation,
                batch,
                ..
            } => {
                assert_eq!(*sequence, 12);
                assert_eq!(*interpretation, test_interpretation());
                assert_eq!(batch.spans()[0].y, 1);
            }
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
        match &batch.events()[1] {
            DisplayStreamEvent::ScanlineBatch {
                sequence,
                interpretation,
                batch,
                ..
            } => {
                assert_eq!(*sequence, 12);
                assert_eq!(*interpretation, test_interpretation());
                assert_eq!(batch.spans()[0].y, 4);
            }
            event => panic!("unexpected event kind: {:?}", event.kind_name()),
        }
    }

    #[test]
    fn interpretation_change_prefixes_frame_update() {
        let batch = DisplayUpdateBatch::with_interpretation_change(
            test_interpretation(),
            DisplayStreamEvent::Frame(DisplayFrame {
                sequence: 9,
                pixels: Arc::<[u8]>::from(vec![1, 2, 3, 4]),
                raster_ms: 0.0,
                crt_blur_ms: 0.0,
                interpretation: test_interpretation(),
            }),
        );

        assert_eq!(batch.events().len(), 2);
        assert!(matches!(
            batch.events()[0],
            DisplayStreamEvent::InterpretationChanged(_)
        ));
        assert!(matches!(batch.events()[1], DisplayStreamEvent::Frame(_)));
    }

    #[test]
    fn single_clear_event_round_trips() {
        let buffer = DisplayUpdateBuffer::new(1);

        assert!(!buffer.publish(DisplayStreamEvent::Clear));
        let batch = buffer.wait_for_batch();
        assert_eq!(batch.events().len(), 1);
        assert!(matches!(batch.events()[0], DisplayStreamEvent::Clear));
    }

    #[test]
    fn single_shutdown_event_round_trips() {
        let buffer = DisplayUpdateBuffer::new(1);

        assert!(!buffer.publish(DisplayStreamEvent::Shutdown));
        let batch = buffer.wait_for_batch();
        assert_eq!(batch.events().len(), 1);
        assert!(matches!(batch.events()[0], DisplayStreamEvent::Shutdown));
    }

    #[test]
    fn producer_frame_output_prefixes_interpretation_change() {
        let batches =
            DisplayUpdateBatch::from_producer_output(DisplayProducerOutput::Frame(DisplayFrame {
                sequence: 13,
                pixels: Arc::<[u8]>::from(vec![1, 2, 3, 4]),
                raster_ms: 0.5,
                crt_blur_ms: 0.0,
                interpretation: test_interpretation(),
            }));

        assert_eq!(batches.len(), 1);
        let events = batches[0].events();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[0],
            DisplayStreamEvent::InterpretationChanged(_)
        ));
        assert!(matches!(events[1], DisplayStreamEvent::Frame(_)));
    }

    #[test]
    fn producer_scanline_output_stays_incremental() {
        let batches =
            DisplayUpdateBatch::from_producer_output(DisplayProducerOutput::ScanlineBatches {
                sequence: 21,
                raster_ms: 1.25,
                crt_blur_ms: 0.0,
                interpretation: test_interpretation(),
                batches: vec![ScanlineBatch::new(vec![ScanlineSpan {
                    y: 4,
                    x: 2,
                    width: 2,
                    pixels: Arc::<[u8]>::from(vec![9, 8, 7, 0xFF, 6, 5, 4, 0xFF]),
                }])],
            });

        assert_eq!(batches.len(), 1);
        let events = batches[0].events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            DisplayStreamEvent::ScanlineBatch { sequence: 21, .. }
        ));
    }
}
