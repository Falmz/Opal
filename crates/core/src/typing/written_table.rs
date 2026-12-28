use super::context;
#[cfg(opal_packed)]
use crate::packed::bytes as dictionary;
#[cfg(not(opal_packed))]
use std::include_bytes as dictionary;
use std::sync::OnceLock;

pub(super) struct Index {
    pub(super) data: &'static [u8],
    pub(super) usage: Vec<f32>,
}

impl Index {
    pub(super) fn get(en: bool) -> &'static Self {
        static RU: OnceLock<Index> = OnceLock::new();
        static EN: OnceLock<Index> = OnceLock::new();
        let slot = if en { &EN } else { &RU };
        slot.get_or_init(|| {
            let data: &[u8] = if en { dictionary!("en_written.bin") } else { dictionary!("ru_written.bin") };
            let usage = context::words(en)
                .iter()
                .map(|w| {
                    let bin = context::usage(w.text).unwrap_or(1200);
                    10.0f32.powf((250. - bin as f32) / 165.)
                })
                .collect();
            Self { data, usage }
        })
    }
    pub(super) fn read(&self, i: usize) -> u32 {
        u32::from_le_bytes(self.data[4 * i..4 * i + 4].try_into().unwrap())
    }
    pub(super) fn pair(&self, first: usize, last: usize, id: usize) -> f32 {
        let mut lo = first;
        let mut hi = last;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let item = self.read(mid);
            match (item & 0x3ffff).cmp(&(id as u32)) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return (item >> 18) as f32,
            }
        }
        0.
    }
}
