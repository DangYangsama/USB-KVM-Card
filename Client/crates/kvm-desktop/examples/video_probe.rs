//! Dev probe: list capture devices/modes/controls, or grab a still at an exact mode.

use std::time::Instant;

use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
};
use nokhwa::Camera;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") | None => list(),
        Some("grab") => {
            let width = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(1920);
            let height = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(1080);
            let fps = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(30);
            let out = args
                .get(4)
                .cloned()
                .unwrap_or_else(|| format!("frame-{width}x{height}.png"));
            let format = args.get(5).map(String::as_str).unwrap_or("auto");
            grab(width, height, fps, format, &out);
        }
        Some("controls") => controls(),
        Some(other) => eprintln!("unknown command {other:?}; use list | controls | grab"),
    }
}

fn devices() -> Vec<(u32, String)> {
    match nokhwa::query(ApiBackend::Auto) {
        Ok(list) => list
            .iter()
            .enumerate()
            .map(|(index, info)| (index as u32, info.human_name()))
            .collect(),
        Err(error) => {
            eprintln!("cannot list devices: {error}");
            Vec::new()
        }
    }
}

fn open(index: u32) -> Option<Camera> {
    Camera::new(
        CameraIndex::Index(index),
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestResolution),
    )
    .map_err(|error| eprintln!("open failed: {error}"))
    .ok()
}

fn list() {
    for (index, name) in devices() {
        println!("#{index}  {name}");
        if let Some(mut camera) = open(index) {
            let mut formats = camera.compatible_camera_formats().unwrap_or_default();
            formats.sort_by_key(|f| {
                std::cmp::Reverse((
                    f.width(),
                    f.height(),
                    f.frame_rate(),
                    format_rank(f.format()),
                ))
            });
            println!("  {} modes", formats.len());
            for format in &formats {
                println!("    {}", describe(format));
            }
        }
    }
}

fn format_rank(format: FrameFormat) -> u8 {
    match format {
        FrameFormat::MJPEG => 0,
        FrameFormat::YUYV => 1,
        _ => 2,
    }
}

fn describe(format: &CameraFormat) -> String {
    format!(
        "{:>5}x{:<5} @ {:>3}fps  {}",
        format.width(),
        format.height(),
        format.frame_rate(),
        format.format()
    )
}

fn controls() {
    for (index, name) in devices() {
        println!("#{index}  {name}");
        if let Some(camera) = open(index) {
            match camera.camera_controls_string() {
                Ok(map) => {
                    let mut entries: Vec<_> = map.iter().collect();
                    entries.sort_by_key(|(key, _)| (*key).clone());
                    for (key, value) in entries {
                        println!("  {key}: {value:?}");
                    }
                    if map.is_empty() {
                        println!("  (no UVC controls)");
                    }
                }
                Err(error) => println!("  controls unavailable: {error}"),
            }
        }
    }
}

fn grab(width: u32, height: u32, fps: u32, format: &str, out: &str) {
    let Some(index) = devices().first().map(|(index, _)| *index) else {
        eprintln!("no capture device");
        return;
    };
    let Some(mut camera) = open(index) else {
        return;
    };

    let preferred: &[FrameFormat] = match format {
        "mjpeg" => &[FrameFormat::MJPEG],
        "yuyv" => &[FrameFormat::YUYV],
        "nv12" => &[FrameFormat::NV12],
        _ => &[FrameFormat::MJPEG, FrameFormat::YUYV, FrameFormat::NV12],
    };
    let mut applied = None;
    for candidate_format in preferred {
        let candidate = CameraFormat::new(
            nokhwa::utils::Resolution::new(width, height),
            *candidate_format,
            fps,
        );
        let request = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(candidate));
        match camera.set_camera_requset(request) {
            Ok(actual) => {
                applied = Some(actual);
                break;
            }
            Err(error) => println!("  {} not usable: {error}", candidate_format),
        }
    }
    match applied {
        Some(format) => println!("applied {}", describe(&format)),
        None => eprintln!("mode {width}x{height}@{fps} is not available; using the default"),
    }

    if let Err(error) = camera.open_stream() {
        eprintln!("open_stream failed: {error}");
        return;
    }
    println!("negotiated {}", describe(&camera.camera_format()));

    let started = Instant::now();
    let mut frames = 0u32;
    let mut last = None;
    while frames < 30 && started.elapsed().as_secs_f32() < 5.0 {
        match camera.frame() {
            Ok(buffer) => {
                if frames >= 24 {
                    last = Some(buffer);
                }
                frames += 1;
            }
            Err(error) => {
                eprintln!("frame failed: {error}");
                break;
            }
        }
    }
    let elapsed = started.elapsed().as_secs_f32();
    println!("captured {frames} frame(s) in {elapsed:.2}s");
    if let Some(sample) = last.as_ref() {
        let encoded = sample.buffer().len();
        let measured = frames as f32 / elapsed.max(0.001);
        println!(
            "raw payload: {encoded} bytes/frame -> {:.1} Mbit/s at {measured:.0} fps",
            encoded as f32 * 8.0 * measured / 1_000_000.0
        );
    }

    let Some(buffer) = last else {
        eprintln!("no frame captured");
        return;
    };
    match buffer.decode_image::<RgbFormat>() {
        Ok(image) => {
            let (w, h) = (image.width(), image.height());
            match image.save(out) {
                Ok(()) => println!("saved {out} ({w}x{h})"),
                Err(error) => eprintln!("cannot save {out}: {error}"),
            }
        }
        Err(error) => eprintln!("decode failed: {error}"),
    }
    let _ = camera.stop_stream();
}
