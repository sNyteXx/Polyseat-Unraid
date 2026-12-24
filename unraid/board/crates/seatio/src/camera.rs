//! Pictures of a seat's screen, small enough to be sent every second.

use std::fs::File;
use std::io::{self, Error, ErrorKind};
use std::os::unix::fs::FileExt;
use std::time::Instant;

use jpeg_encoder::{ColorType, Encoder};

use crate::scale::{Format, Scaler, fit};
use crate::seat::{PATIENCE, Seat};
use crate::wire::{Arg, Kind, Wire, memory_file};

/// No screen is larger, and nobody gets to make this process reserve more than one would need.
const LARGEST: u32 = 16384;
const LIMIT: u64 = 256 << 20;

/// How often a picture is tried again when the screen changed its size in the middle of it.
const TRIES: usize = 4;

/// A picture as a JPEG file.
#[derive(Clone, Debug)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

/// Looks at the seat's screen.
///
/// Keeps memory for one full picture as long as it exists, about 33 MB for a screen in 4K, so drop
/// it when nobody looks. After an error it is of no use any more, except when no picture came in
/// time.
pub struct Camera {
    wire: Wire,
    manager: u32,
    /// Whether sway says when it has listed everything a buffer has to be.
    says_done: bool,
    shm: u32,
    /// The screen, by the number sway offers it under and by ours.
    output: Option<(u32, u32)>,
    buffer: Option<Buffer>,
}

/// What sway wants a picture to be written into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    format: u32,
    width: u32,
    height: u32,
    stride: u32,
}

struct Buffer {
    shape: Shape,
    file: File,
    object: u32,
}

impl Camera {
    pub fn connect(seat: &Seat) -> io::Result<Camera> {
        let deadline = Instant::now() + PATIENCE;
        Camera::over(Wire::connect(seat, deadline)?, deadline)
    }

    fn over(mut wire: Wire, deadline: Instant) -> io::Result<Camera> {
        let manager = wire.bind("zwlr_screencopy_manager_v1", 3, Kind::Screencopy)?;
        let says_done = wire
            .offer("zwlr_screencopy_manager_v1")
            .is_some_and(|g| g.version >= 3);
        let shm = wire.bind("wl_shm", 1, Kind::Shm)?;
        wire.roundtrip(deadline)?;
        Ok(Camera {
            wire,
            manager,
            says_done,
            shm,
            output: None,
            buffer: None,
        })
    }

    /// Takes a picture, with the pointer in it if one is shown, and makes it at most so wide. The
    /// quality goes from 1 to 100; 60 to 75 is right for a phone.
    ///
    /// Takes three seconds at most. Each picture makes the seat's graphics card hand over a full
    /// screen, so take no more than somebody looks at.
    pub fn shot(&mut self, max_width: u32, quality: u8) -> io::Result<Shot> {
        let (width, height, rgb) = self.picture(max_width)?;
        let mut jpeg = Vec::new();
        // Both fit: no side is longer than LARGEST.
        Encoder::new(&mut jpeg, quality.clamp(1, 100))
            .encode(&rgb, width as u16, height as u16, ColorType::Rgb)
            .map_err(Error::other)?;
        Ok(Shot {
            width,
            height,
            jpeg,
        })
    }

    /// The screen as red, green and blue, a byte each, after its width and height.
    fn picture(&mut self, max_width: u32) -> io::Result<(u32, u32, Vec<u8>)> {
        let deadline = Instant::now() + PATIENCE;
        for _ in 0..TRIES {
            if let Some(upside_down) = self.capture(deadline)? {
                return self.develop(upside_down, max_width);
            }
        }
        Err(Error::other("sway took no picture of the seat's screen"))
    }

    /// Has sway write the screen into our buffer. True if it is upside down, None if it failed,
    /// which it does when the screen just changed.
    fn capture(&mut self, deadline: Instant) -> io::Result<Option<bool>> {
        // What came in since the last time says whether the screen is still the same.
        while self.wire.next(None)?.is_some() {}
        let output = self.screen()?;
        let frame = self.wire.create(Kind::Frame);
        self.wire.request(
            self.manager,
            0,
            &[Arg::Uint(frame), Arg::Int(1), Arg::Uint(output)],
        );
        let done = self.expose(frame, deadline);
        self.wire.request(frame, 1, &[]);
        self.wire.forget(frame);
        if done.is_err() {
            // sway may still write into the buffer some day.
            self.discard();
        }
        done
    }

    fn expose(&mut self, frame: u32, deadline: Instant) -> io::Result<Option<bool>> {
        self.wire.flush(deadline)?;
        let mut shape = None;
        let mut upside_down = false;
        let mut asked = false;
        loop {
            // Without a deadline there would be none to wait for, so this always is one.
            let Some(mut event) = self.wire.next(Some(deadline))? else {
                continue;
            };
            if event.object != frame {
                continue;
            }
            match event.opcode {
                0 => {
                    let (format, width) = (event.uint()?, event.uint()?);
                    shape = Some(Shape {
                        format,
                        width,
                        height: event.uint()?,
                        stride: event.uint()?,
                    });
                }
                1 => upside_down = event.uint()? & 1 != 0,
                2 => return Ok(Some(upside_down)),
                3 => return Ok(None),
                _ => {}
            }
            // An old sway offers one kind of buffer and says nothing after it. A frame is copied
            // once; asked again and again, this would never come to an end.
            if !asked && event.opcode == if self.says_done { 6 } else { 0 } {
                asked = true;
                let shape = shape.ok_or_else(|| {
                    Error::new(ErrorKind::Unsupported, "sway offers no picture in memory")
                })?;
                let buffer = self.buffer(shape)?;
                self.wire.request(frame, 0, &[Arg::Uint(buffer)]);
                self.wire.flush(deadline)?;
            }
        }
    }

    /// The seat has one screen. It may be another one than last time.
    fn screen(&mut self) -> io::Result<u32> {
        let offered = self.wire.offer("wl_output").map(|g| g.name);
        let Some(name) = offered else {
            return Err(Error::new(
                ErrorKind::NotFound,
                "the seat has no screen that is switched on",
            ));
        };
        if let Some((known, object)) = self.output
            && known == name
        {
            return Ok(object);
        }
        // The old object stays with sway until the end. There is no way to give one back that every
        // version has.
        let object = self.wire.bind("wl_output", 1, Kind::Output)?;
        self.output = Some((name, object));
        Ok(object)
    }

    /// The last buffer again if it still fits, or else a new one in its place.
    fn buffer(&mut self, shape: Shape) -> io::Result<u32> {
        if let Some(buffer) = &self.buffer
            && buffer.shape == shape
        {
            return Ok(buffer.object);
        }
        let size = check(shape)?;
        self.discard();
        let file = memory_file(&[], size.into())?;
        let copy = file.try_clone()?;
        let pool = self.wire.create(Kind::Pool);
        self.wire.attach(file);
        self.wire
            .request(self.shm, 0, &[Arg::Uint(pool), Arg::Uint(size)]);
        let object = self.wire.create(Kind::Buffer);
        let Shape {
            format,
            width,
            height,
            stride,
        } = shape;
        self.wire.request(
            pool,
            0,
            &[
                Arg::Uint(object),
                Arg::Int(0),
                Arg::Uint(width),
                Arg::Uint(height),
                Arg::Uint(stride),
                Arg::Uint(format),
            ],
        );
        // The buffer keeps what it needs of the pool.
        self.wire.request(pool, 1, &[]);
        self.wire.forget(pool);
        self.buffer = Some(Buffer {
            shape,
            file: copy.into(),
            object,
        });
        Ok(object)
    }

    fn discard(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            self.wire.request(buffer.object, 0, &[]);
            self.wire.forget(buffer.object);
        }
    }

    fn develop(&self, upside_down: bool, max_width: u32) -> io::Result<(u32, u32, Vec<u8>)> {
        let Some(Buffer { shape, file, .. }) = &self.buffer else {
            return Err(ErrorKind::NotFound.into());
        };
        let Shape {
            width,
            height,
            stride,
            ..
        } = *shape;
        let format = format(*shape)?;
        let (small, low) = fit(width, height, max_width);
        let mut scaler = Scaler::new((width, height), (small, low));
        // Read row by row instead of mapped: the picture would count as memory of this process.
        let mut row = vec![0; width as usize * format.bytes()];
        let mut rgb = vec![0; width as usize * 3];
        for y in 0..height {
            let y = if upside_down { height - 1 - y } else { y };
            file.read_exact_at(&mut row, u64::from(y) * u64::from(stride))?;
            format.unpack(&row, &mut rgb);
            scaler.row(&rgb);
        }
        Ok((small, low, scaler.rgb))
    }
}

fn format(shape: Shape) -> io::Result<Format> {
    Format::from_shm(shape.format).ok_or_else(|| {
        let why = format!(
            "the seat's picture has the pixel format {:#010x}, which is not known here",
            shape.format
        );
        Error::new(ErrorKind::Unsupported, why)
    })
}

/// The size of a buffer of this shape, if it makes any sense.
fn check(shape: Shape) -> io::Result<u32> {
    let Shape {
        width,
        height,
        stride,
        ..
    } = shape;
    let row = u64::from(width) * format(shape)?.bytes() as u64;
    let size = u64::from(stride) * u64::from(height);
    let good = (1..=LARGEST).contains(&width)
        && (1..=LARGEST).contains(&height)
        && u64::from(stride) >= row
        && size <= LIMIT;
    if !good {
        let why =
            format!("a picture of {width} by {height} with {stride} bytes per row makes no sense");
        return Err(Error::new(ErrorKind::InvalidData, why));
    }
    Ok(size as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{End, Scene, colour, sway};
    use std::thread::JoinHandle;
    use std::time::Duration;

    fn scene(format: &'static [u8; 4], width: u32, height: u32, stride: u32) -> Scene {
        Scene {
            format,
            width,
            height,
            stride,
            upside_down: false,
            end: End::Ready,
        }
    }

    fn ending(end: End) -> Scene {
        Scene {
            end,
            ..scene(b"XR24", 40, 30, 160)
        }
    }

    fn looking_at(version: u32, scenes: Vec<Scene>) -> (Camera, JoinHandle<Vec<String>>) {
        let deadline = Instant::now() + PATIENCE;
        let (stream, sway) = sway(version, scenes);
        let wire = Wire::over(stream, deadline).unwrap();
        (Camera::over(wire, deadline).unwrap(), sway)
    }

    fn check_all(picture: (u32, u32, Vec<u8>), scene: &Scene) {
        let (width, height, rgb) = picture;
        assert_eq!((width, height), (scene.width, scene.height));
        let expected: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| colour(x, y)))
            .collect();
        assert!(rgb == expected, "wrong colours for {scene:?}");
    }

    #[test]
    fn every_format_and_every_kind_of_row() {
        let mut scenes = Vec::new();
        for format in [
            b"XR24", b"AR24", b"XB24", b"AB24", b"XR30", b"AR30", b"XB30", b"AB30",
        ] {
            scenes.push(scene(format, 322, 57, 322 * 4));
            scenes.push(scene(format, 321, 57, 321 * 4 + 60));
        }
        // What NVIDIA hands out: rows as long as their pixels, which is no multiple of four here.
        for format in [b"RG24", b"BG24"] {
            for (width, stride) in [(320, 960), (322, 966), (321, 963), (321, 964), (321, 1024)] {
                scenes.push(scene(format, width, 57, stride));
            }
        }
        let turned = scenes.iter().map(|s| Scene {
            upside_down: true,
            ..s.clone()
        });
        let scenes: Vec<Scene> = scenes.iter().cloned().chain(turned).collect();
        for version in [1, 3, 4] {
            let (mut camera, sway) = looking_at(version, scenes.clone());
            for scene in &scenes {
                check_all(camera.picture(4000).unwrap(), scene);
            }
            drop(camera);
            sway.join().unwrap();
        }
    }

    #[test]
    fn one_buffer_for_all_pictures_of_a_size() {
        let small = scene(b"RG24", 41, 30, 123);
        let large = scene(b"RG24", 82, 60, 246);
        let scenes = [&small, &small, &small, &large, &large, &small].map(Clone::clone);
        let (mut camera, sway) = looking_at(3, scenes.to_vec());
        for scene in &scenes {
            check_all(camera.picture(100).unwrap(), scene);
        }
        // Made smaller it is as wide as asked, and nothing of the last picture is left in it.
        drop(camera);
        assert_eq!(
            sway.join().unwrap(),
            [
                "screen 3",
                "buffer 41 30 123",
                "buffer gone",
                "buffer 82 60 246",
                "buffer gone",
                "buffer 41 30 123"
            ]
        );
    }

    #[test]
    fn a_failure_is_no_reason_to_give_up() {
        let good = ending(End::Ready);
        let (mut camera, sway) = looking_at(
            3,
            vec![
                ending(End::Failed),
                ending(End::Failed),
                good.clone(),
                ending(End::OtherScreen),
                good.clone(),
            ],
        );
        check_all(camera.picture(100).unwrap(), &good);
        check_all(camera.picture(100).unwrap(), &good);
        drop(camera);
        assert_eq!(
            sway.join().unwrap(),
            ["screen 3", "buffer 40 30 160", "screen 4"]
        );

        // But there is an end to it, and the next picture may be good again.
        let mut scenes = vec![ending(End::Failed); TRIES];
        scenes.push(good.clone());
        let (mut camera, _sway) = looking_at(3, scenes);
        assert_eq!(
            camera.picture(100).unwrap_err().to_string(),
            "sway took no picture of the seat's screen"
        );
        check_all(camera.picture(100).unwrap(), &good);
    }

    #[test]
    fn a_seat_without_a_screen() {
        let (mut camera, _sway) = looking_at(3, vec![ending(End::NoScreen)]);
        for _ in 0..2 {
            let error = camera.picture(100).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
        }
    }

    #[test]
    fn no_picture_takes_longer_than_three_seconds() {
        let good = ending(End::Ready);
        let scenes = vec![good.clone(), ending(End::Silence), good.clone()];
        let (mut camera, sway) = looking_at(3, scenes);
        check_all(camera.picture(100).unwrap(), &good);
        let start = Instant::now();
        let error = camera.picture(100).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut, "{error}");
        assert!(start.elapsed() >= PATIENCE && start.elapsed() < PATIENCE * 3 / 2);
        // The late one may still be written, so the next gets another buffer.
        check_all(camera.picture(100).unwrap(), &good);
        drop(camera);
        assert_eq!(
            sway.join().unwrap(),
            [
                "screen 3",
                "buffer 40 30 160",
                "buffer gone",
                "buffer 40 30 160"
            ]
        );
    }

    #[test]
    fn a_sway_that_only_talks_is_left_alone() {
        let (mut camera, sway) = looking_at(3, vec![ending(End::Flood)]);
        let start = Instant::now();
        let error = camera.picture(100).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ConnectionAborted, "{error}");
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(camera);
        sway.join().unwrap();
    }

    /// Each answer to such a sway used to start the count of what it may say anew.
    #[test]
    fn a_sway_that_never_gets_to_the_picture_is_asked_once() {
        for version in [1, 3] {
            let good = ending(End::Ready);
            let (mut camera, sway) = looking_at(version, vec![ending(End::Again), good.clone()]);
            let start = Instant::now();
            let error = camera.picture(100).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::TimedOut, "{error}");
            assert!(start.elapsed() < PATIENCE * 3 / 2);
            check_all(camera.picture(100).unwrap(), &good);
            drop(camera);
            let asked = sway.join().unwrap();
            let copies = asked.iter().filter(|a| *a == "copy again").count();
            assert_eq!(copies, 1, "{asked:?}");
        }
    }

    #[test]
    fn what_sway_complains_about_is_told() {
        let (mut camera, _sway) = looking_at(3, vec![ending(End::Error)]);
        for _ in 0..2 {
            assert_eq!(
                camera.picture(100).unwrap_err().to_string(),
                "sway ended the connection: invalid buffer (Frame, error 2)"
            );
        }
    }

    #[test]
    fn a_picture_that_makes_no_sense_is_refused() {
        for (scene, kind) in [
            (scene(b"XR24", 0, 30, 160), ErrorKind::InvalidData),
            (scene(b"XR24", 40, 30, 159), ErrorKind::InvalidData),
            (scene(b"RG24", 41, 30, 122), ErrorKind::InvalidData),
            (scene(b"XR24", 16384, 16384, 65536), ErrorKind::InvalidData),
            (scene(b"NV12", 40, 30, 160), ErrorKind::Unsupported),
        ] {
            let (mut camera, sway) = looking_at(3, vec![scene.clone()]);
            let error = camera.picture(100).unwrap_err();
            assert_eq!(error.kind(), kind, "{scene:?}: {error}");
            drop(camera);
            // Nothing was reserved for it.
            assert_eq!(sway.join().unwrap(), ["screen 3"]);
        }
    }

    #[test]
    fn shapes_that_make_sense() {
        let shape = |format, width, height, stride| Shape {
            format,
            width,
            height,
            stride,
        };
        assert_eq!(check(shape(1, 3840, 2160, 15360)).unwrap(), 33_177_600);
        // Three bytes per pixel, unpadded and padded.
        let rg24 = u32::from_le_bytes(*b"RG24");
        assert_eq!(check(shape(rg24, 1366, 768, 4098)).unwrap(), 4098 * 768);
        assert_eq!(check(shape(rg24, 1366, 768, 4100)).unwrap(), 4100 * 768);
        for bad in [
            shape(1, 0, 10, 40),
            shape(1, 10, 0, 40),
            shape(1, 10, 10, 39),
            shape(1, 20000, 10, 80000),
            shape(1, 16384, 16384, 65536),
            shape(1, 10, 16384, u32::MAX),
            shape(1, u32::MAX, u32::MAX, u32::MAX),
        ] {
            assert_eq!(
                check(bad).unwrap_err().kind(),
                ErrorKind::InvalidData,
                "{bad:?}"
            );
        }
        assert_eq!(
            check(shape(7, 10, 10, 40)).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
}
