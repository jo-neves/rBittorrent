//! Spike: decodes video with libmpv and shows it inside a gpui-kit window, then seeks.
//! Usage: video <clip> <output dir>. The clip is red for 0-2 s, green for 2-4 s, blue after that.
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use gpui_kit::{component::button::Button, prelude::*, *};
use image::{Frame, RgbaImage};
use libmpv2_sys as mpv;
use rbittorrent::libtorrent;
use std::{
    ffi::{CStr, CString, c_int, c_void},
    path::{Path, PathBuf},
    process::Command,
    ptr,
    sync::{Arc, mpsc::{Receiver, Sender, SyncSender, TryRecvError, TrySendError, channel, sync_channel}},
    thread,
    time::{Duration, Instant},
};

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

fn check(code: c_int) -> Result<()> {
    if code >= 0 {
        return Ok(());
    }
    // SAFETY: mpv returns a static string for every error code.
    let text = unsafe { CStr::from_ptr(mpv::mpv_error_string(code)) };
    Err(anyhow!("mpv: {}", text.to_string_lossy()))
}

struct Player {
    handle: *mut mpv::mpv_handle,
    render: *mut mpv::mpv_render_context,
}

impl Player {
    fn open(clip: &str) -> Result<Self> {
        // SAFETY: every pointer passed below outlives the call that receives it.
        unsafe {
            let handle = mpv::mpv_create();
            ensure!(!handle.is_null(), "mpv_create failed");
            let mut player = Self { handle, render: ptr::null_mut() };
            for (key, value) in [("vo", "libmpv"), ("ao", "null"), ("hwdec", "no"), ("keep-open", "yes"), ("config", "no"), ("pause", "yes")] {
                let (key, value) = (CString::new(key)?, CString::new(value)?);
                check(mpv::mpv_set_option_string(handle, key.as_ptr(), value.as_ptr()))?;
            }
            check(mpv::mpv_initialize(handle))?;
            let mut params = [
                param(mpv::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE, c"sw".as_ptr().cast_mut().cast()),
                param(0, ptr::null_mut()),
            ];
            check(mpv::mpv_render_context_create(&mut player.render, handle, params.as_mut_ptr()))?;
            player.command(&["loadfile", clip])?;
            Ok(player)
        }
    }

    fn command(&self, args: &[&str]) -> Result<()> {
        let args = args.iter().map(|a| CString::new(*a)).collect::<Result<Vec<_>, _>>()?;
        let mut raw: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
        raw.push(ptr::null());
        // SAFETY: `raw` is null-terminated and `args` keeps the strings alive.
        check(unsafe { mpv::mpv_command(self.handle, raw.as_mut_ptr()) })
    }

    /// Returns the next BGRA frame, if mpv has a new one.
    fn next_frame(&self) -> Result<Option<(Vec<u8>, Duration)>> {
        // SAFETY: the buffer is WIDTH * HEIGHT * 4 bytes, as the size and stride say.
        unsafe {
            if mpv::mpv_render_context_update(self.render) & u64::from(mpv::mpv_render_update_flag_MPV_RENDER_UPDATE_FRAME) == 0 {
                return Ok(None);
            }
            let mut pixels = vec![0_u8; WIDTH * HEIGHT * 4];
            let mut size = [WIDTH as c_int, HEIGHT as c_int];
            let mut stride = WIDTH * 4;
            let mut wait_for_display_time: c_int = 0;
            let mut params = [
                param(mpv::mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE, size.as_mut_ptr().cast()),
                param(mpv::mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT, c"bgr0".as_ptr().cast_mut().cast()),
                param(mpv::mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE, ptr::from_mut(&mut stride).cast()),
                param(mpv::mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER, pixels.as_mut_ptr().cast()),
                param(mpv::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, ptr::from_mut(&mut wait_for_display_time).cast()),
                param(0, ptr::null_mut()),
            ];
            let started = Instant::now();
            check(mpv::mpv_render_context_render(self.render, params.as_mut_ptr()))?;
            let cost = started.elapsed();
            // mpv leaves the fourth byte undefined; GPUI reads it as alpha.
            pixels.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            Ok(Some((pixels, cost)))
        }
    }
}

fn param(kind: mpv::mpv_render_param_type, data: *mut c_void) -> mpv::mpv_render_param {
    mpv::mpv_render_param { type_: kind, data }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: both were created in `open`; the render context must go first.
        unsafe {
            if !self.render.is_null() {
                mpv::mpv_render_context_free(self.render);
            }
            mpv::mpv_terminate_destroy(self.handle);
        }
    }
}

/// Decodes off the UI thread. A bounded channel stops frames piling up when the UI is slow.
fn decode(clip: &str, frames: &SyncSender<Vec<u8>>, commands: &Receiver<Vec<String>>) -> Result<()> {
    let player = Player::open(clip)?;
    let (mut count, mut spent) = (0_u32, Duration::ZERO);
    let mut pending: Option<Vec<u8>> = None;
    loop {
        // Dropping the command sender is the stop signal. It is checked while a frame waits too:
        // a blocking send would hang shutdown, because GPUI stops reading frames once it quits.
        match commands.try_recv() {
            Ok(command) => player.command(&command.iter().map(String::as_str).collect::<Vec<_>>())?,
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }
        if let Some(pixels) = pending.take() {
            match frames.try_send(pixels) {
                Ok(()) => {}
                Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(pixels)) => {
                    pending = Some(pixels);
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
            }
        }
        let Some((pixels, cost)) = player.next_frame()? else {
            thread::sleep(Duration::from_millis(2));
            continue;
        };
        pending = Some(pixels);
        count += 1;
        spent += cost;
    }
    println!("decoder: {count} frames, {:?} average mpv render call at {WIDTH}x{HEIGHT}", spent / count.max(1));
    Ok(())
}

struct VideoView {
    frame: Option<Arc<RenderImage>>,
    shown: u32,
}

impl VideoView {
    fn show(&mut self, pixels: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = RgbaImage::from_raw(WIDTH as u32, HEIGHT as u32, pixels) else { return };
        let next = Arc::new(RenderImage::new(vec![Frame::new(buffer)]));
        // Without this GPUI keeps every frame in its texture atlas.
        if let Some(old) = self.frame.replace(next) {
            cx.drop_image(old, Some(window));
        }
        self.shown += 1;
        cx.notify();
    }
}

impl Render for VideoView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x20_20_20))
            .child(div().flex_1().min_h_0().w_full().children(self.frame.clone().map(|f| img(f).size_full())))
            .child(div().p_2().child(Button::new("spike").label("gpui-kit button")))
    }
}

fn is_near(actual: [u8; 3], wanted: [u8; 3]) -> bool {
    actual.iter().zip(wanted).all(|(a, w)| a.abs_diff(w) < 40)
}

/// Captures the window: from GPUI where it can, otherwise from the X display.
fn capture(window: &Window, path: &Path) -> Result<[u8; 3]> {
    let shot = match window.render_to_image() {
        Ok(shot) => {
            shot.save(path)?;
            shot
        }
        Err(_) if cfg!(target_os = "linux") => {
            let display = std::env::var("DISPLAY").context("DISPLAY")?;
            let status = Command::new("ffmpeg")
                .args(["-loglevel", "error", "-y", "-f", "x11grab", "-video_size", "1280x800", "-i", &display, "-frames:v", "1"])
                .arg(path)
                .status()?;
            ensure!(status.success(), "x11grab failed");
            image::open(path)?.to_rgba8()
        }
        Err(error) => return Err(error),
    };
    let [r, g, b, _] = shot.get_pixel(shot.width() / 2, shot.height() / 3).0;
    Ok([r, g, b])
}

async fn expect_colour(view: &WindowHandleView, name: &str, wanted: [u8; 3], out: &Path, cx: &mut AsyncApp) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let path = out.join(format!("{name}.png"));
    loop {
        cx.background_executor().timer(Duration::from_millis(300)).await;
        let colour = view.0.update(cx, |_, window, _| capture(window, &path))??;
        if is_near(colour, wanted) {
            println!("{name}: window shows {colour:?}");
            return Ok(());
        }
        if Instant::now() > deadline {
            bail!("{name}: window shows {colour:?}, expected {wanted:?}");
        }
    }
}

struct WindowHandleView(AnyWindowHandle, Entity<VideoView>);

async fn run(frames: Receiver<Vec<u8>>, commands: Sender<Vec<String>>, decoder: thread::JoinHandle<Result<()>>, out: PathBuf, cx: &mut AsyncApp) -> Result<()> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(780.))))),
        ..Default::default()
    };
    let opened = cx.update(|cx| open_window(options, cx, |_, cx| cx.new(|_| VideoView { frame: None, shown: 0 })));
    let (window, entity) = opened.await?;
    let view = WindowHandleView(window, entity.clone());
    let pump = cx.spawn(async move |cx| {
        loop {
            match frames.try_recv() {
                Ok(pixels) => {
                    let result = window.update(cx, |_, window, cx| entity.update(cx, |view, cx| view.show(pixels, window, cx)));
                    if result.is_err() {
                        return;
                    }
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            cx.background_executor().timer(Duration::from_millis(4)).await;
        }
    });
    expect_colour(&view, "1-start-red", RED, &out, cx).await?;
    // Starts paused so a slow window cannot miss the first colour.
    commands.send(["set", "pause", "no"].map(String::from).to_vec())?;
    commands.send(["seek", "7", "absolute+exact"].map(String::from).to_vec())?;
    expect_colour(&view, "2-after-seek-blue", BLUE, &out, cx).await?;
    let shown_at_seek = view.1.read_with(cx, |view, _| view.shown);
    let deadline = Instant::now() + Duration::from_secs(20);
    let shown = loop {
        let shown = view.1.read_with(cx, |view, _| view.shown);
        if shown >= shown_at_seek + 10 {
            break shown;
        }
        ensure!(Instant::now() < deadline, "playback stalled after the seek at {shown} frames");
        cx.background_executor().timer(Duration::from_millis(20)).await;
    };
    println!("{shown} frames shown");
    drop(commands);
    drop(pump);
    // The decoder must stop by itself. Checked here because GPUI ends the process on quit on macOS.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !decoder.is_finished() {
        ensure!(Instant::now() < deadline, "the decoder did not stop");
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    decoder.join().map_err(|_| anyhow!("decoder panicked"))??;
    println!("PASS video: libmpv frames shown in a gpui-kit window, seek works");
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let clip = args.next().context("usage: video <clip> <output dir>")?;
    let out = PathBuf::from(args.next().context("usage: video <clip> <output dir>")?);
    std::fs::create_dir_all(&out)?;
    // Links libtorrent and libmpv into one binary, as the app will.
    println!("libtorrent {} in the same process", libtorrent::library_version());

    let (frame_tx, frame_rx) = sync_channel(2);
    let (command_tx, command_rx) = channel();
    let decoder = thread::spawn(move || decode(&clip, &frame_tx, &command_rx));
    let (result_tx, result_rx) = channel();
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        cx.spawn(async move |cx| {
            let result = run(frame_rx, command_tx, decoder, out, cx).await;
            let failed = result.is_err();
            if let Err(error) = &result {
                eprintln!("FAIL video: {error:#}");
            }
            // GPUI may exit the process on quit, so a failure has to set the code here.
            if failed {
                std::process::exit(1);
            }
            let _ = result_tx.send(());
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    result_rx.try_recv().context("the window closed before the checks finished")?;
    Ok(())
}
