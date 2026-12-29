use crate::device_lease::{DEVICE_LEASE, EncodeLease};
use crate::grok_decoder::pack_xyz12le;
use excalibur::gpu::{self, DecodeColour, Picture};

pub struct Xyz12lePicture {
    pub width: u32,
    pub height: u32,
    pub samples: Vec<u8>,
}

pub trait FrameQueue: Send + Sync + 'static {
    type Frame: AsRef<[u8]> + Send;

    fn next(&self) -> Option<Self::Frame>;

    fn finished(&self, frame: Self::Frame, picture: Option<Xyz12lePicture>);
}

struct PackedQueue<Q>(Q);

impl<Q: FrameQueue> gpu::DecodeQueue for PackedQueue<Q> {
    type Frame = Q::Frame;

    fn next(&self) -> Option<Q::Frame> {
        self.0.next()
    }

    fn finished(&self, frame: Q::Frame, picture: Option<Picture>) {
        let packed = picture.and_then(xyz12le_picture);
        if packed.is_some() {
            crate::grok_encoder::count_batch_accelerated_frame();
        }
        self.0.finished(frame, packed);
    }
}

fn xyz12le_picture(picture: Picture) -> Option<Xyz12lePicture> {
    let Picture::Planes {
        width,
        height,
        precision,
        planes,
        stride,
    } = picture
    else {
        return None;
    };
    let planes = <[&[i32]; 3]>::try_from(planes).ok()?;
    Some(Xyz12lePicture {
        width,
        height,
        samples: pack_xyz12le(planes, width as usize, stride, precision),
    })
}

pub struct DecodeBatch {
    batch: gpu::DecodeBatch,
    _lease: EncodeLease<'static>,
}

impl DecodeBatch {
    pub fn begin(codestream: &[u8], queue: impl FrameQueue) -> Result<Option<Self>, String> {
        let Some(device) = crate::grok_encoder::active_device() else {
            return Ok(None);
        };
        if DEVICE_LEASE.encode_wants_the_device() {
            return Ok(None);
        }
        let lease = DEVICE_LEASE.acquire_for_encode();
        let batch = device
            .begin_decode(codestream, DecodeColour::Codestream, PackedQueue(queue))
            .map_err(|e| e.to_string())?;
        Ok(batch.map(|batch| Self {
            batch,
            _lease: lease,
        }))
    }

    pub fn end(self) -> Result<(), String> {
        self.batch.end().map_err(|e| e.to_string())
    }
}
