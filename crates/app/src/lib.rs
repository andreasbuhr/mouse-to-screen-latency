//! The web page around the tracker: camera, status texts and drawing.

mod camera;
mod draw;

use std::cell::RefCell;
use std::rc::Rc;

use tracker::geometry::{Point, Rect};
use tracker::{Layout, Status, Tracker};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    CanvasRenderingContext2d, Document, Element, HtmlCanvasElement, HtmlElement, HtmlVideoElement,
    Window,
};

use draw::Chart;

/// Width of the tracked picture. The second value is for slow computers.
const WIDTHS: [u32; 2] = [960, 640];
/// Seconds without markers after which the next camera gets its turn.
const PATIENCE: f64 = 10.0;

#[wasm_bindgen]
extern "C" {
    /// Not every browser has this method, so its presence is checked first.
    #[derive(Clone)]
    type FrameSource;
    #[wasm_bindgen(method, js_name = requestVideoFrameCallback)]
    fn request_video_frame_callback(this: &FrameSource, callback: &js_sys::Function) -> u32;
    #[wasm_bindgen(method, getter, js_name = requestVideoFrameCallback)]
    fn has_video_frame_callback(this: &FrameSource) -> JsValue;

    type FrameInfo;
    /// When the camera took the picture, in milliseconds.
    #[wasm_bindgen(method, getter, js_name = captureTime)]
    fn capture_time(this: &FrameInfo) -> Option<f64>;
    /// Position in the film, in seconds.
    #[wasm_bindgen(method, getter, js_name = mediaTime)]
    fn media_time(this: &FrameInfo) -> f64;
}

struct App {
    window: Window,
    document: Document,
    video: HtmlVideoElement,
    grabber: CanvasRenderingContext2d,
    grabber_canvas: HtmlCanvasElement,
    view_canvas: HtmlCanvasElement,
    view: CanvasRenderingContext2d,
    view_buffer: Vec<u8>,
    tracks: Chart,
    matches: Chart,
    tracker: Option<Tracker>,
    frames: u64,
    camera: String,
    /// The current camera has shown the markers at least once.
    camera_proved: bool,
    /// Since when no markers are visible, on the clock of the page.
    searching_since: f64,
    switching: bool,
    /// Index into `WIDTHS`.
    size: usize,
    /// Mean time in ms spent per picture, and between two pictures.
    work: f64,
    interval: f64,
    last_frame: f64,
    cursor_size: u32,
    /// Brightness of the markers on the page, 0 before it is set.
    marker_light: f64,
}

const MARKERS: [&str; 4] = ["marker-tl", "marker-tr", "marker-br", "marker-bl"];

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;

    // Part of the program and not of the HTML file, so that it is right even if
    // the browser still has an old file.
    by_id(&document, "version").set_text_content(option_env!("SITE_VERSION"));

    // On a phone there is nothing to measure, so do not ask for the camera.
    let pointer = window.match_media("(any-pointer: fine)")?;
    if !pointer.is_some_and(|m| m.matches()) {
        by_id(&document, "instruction").set_text_content(Some(
            "Open this page on a computer with a mouse and a webcam.",
        ));
        return Ok(());
    }

    let grabber_canvas: HtmlCanvasElement = document.create_element("canvas")?.unchecked_into();
    let options = web_sys::ContextAttributes2d::new();
    options.set_will_read_frequently(true);
    let grabber = grabber_canvas
        .get_context_with_context_options("2d", &options)?
        .ok_or("no 2d context")?
        .unchecked_into();
    let view_canvas: HtmlCanvasElement = by_id(&document, "view").unchecked_into();
    let app = App {
        video: by_id(&document, "video").unchecked_into(),
        grabber,
        grabber_canvas,
        view: draw::context(&view_canvas),
        view_canvas,
        view_buffer: Vec::new(),
        tracks: Chart::new(by_id(&document, "tracks").unchecked_into()),
        matches: Chart::new(by_id(&document, "match").unchecked_into()),
        tracker: None,
        frames: 0,
        camera: String::new(),
        camera_proved: false,
        searching_since: 0.0,
        switching: false,
        size: 0,
        work: 0.0,
        interval: 33.0,
        last_frame: 0.0,
        cursor_size: 0,
        marker_light: 0.0,
        window,
        document,
    };
    let app = Rc::new(RefCell::new(app));
    app.borrow_mut().charts()?;
    listen_for_frames(&app)?;
    listen_for_devices(&app)?;
    let wanted = camera::remembered(&app.borrow().window);
    app.borrow()
        .instruct("Please allow this page to use the webcam.");
    open_camera(&app, wanted);
    Ok(())
}

fn by_id(document: &Document, id: &str) -> Element {
    document
        .get_element_by_id(id)
        .unwrap_or_else(|| panic!("the page has no element #{id}"))
}

fn open_camera(app: &Rc<RefCell<App>>, id: Option<String>) {
    let (window, video) = {
        let mut app = app.borrow_mut();
        if app.switching {
            return;
        }
        app.switching = true;
        (app.window.clone(), app.video.clone())
    };
    let app = Rc::clone(app);
    spawn_local(async move {
        let result = camera::open(&window, &video, id.as_deref()).await;
        let mut app = app.borrow_mut();
        app.switching = false;
        app.camera_proved = false;
        app.searching_since = app.time();
        app.tracker = None;
        match result {
            Ok(id) => app.camera = id,
            Err(error) => app.instruct(camera::explain(&error)),
        }
    });
}

/// Tries again when a camera is plugged in.
fn listen_for_devices(app: &Rc<RefCell<App>>) -> Result<(), JsValue> {
    let devices = app.borrow().window.navigator().media_devices();
    let Ok(devices) = devices else { return Ok(()) };
    if devices.is_undefined() {
        return Ok(());
    }
    let app = Rc::clone(app);
    let changed = Closure::<dyn FnMut()>::new(move || {
        let idle = !camera::is_live(&app.borrow().video);
        if idle {
            open_camera(&app, None);
        }
    });
    devices.set_ondevicechange(Some(changed.as_ref().unchecked_ref()));
    changed.forget();
    Ok(())
}

/// Calls `App::frame` for every new picture of the camera.
fn listen_for_frames(app: &Rc<RefCell<App>>) -> Result<(), JsValue> {
    let source: FrameSource = app.borrow().video.clone().unchecked_into();
    let window = app.borrow().window.clone();
    let precise = source.has_video_frame_callback().is_function();
    let callback = Rc::new(RefCell::new(None::<Closure<dyn FnMut(f64, JsValue)>>));
    let next = {
        let callback = Rc::clone(&callback);
        move || -> Result<(), JsValue> {
            let callback = callback.borrow();
            let function = callback
                .as_ref()
                .ok_or("no callback")?
                .as_ref()
                .unchecked_ref();
            if precise {
                source.request_video_frame_callback(function);
            } else {
                window.request_animation_frame(function)?;
            }
            Ok(())
        }
    };
    let again = next.clone();
    let app = Rc::clone(app);
    let mut seen = -1.0;
    let mut repeated = 0;
    *callback.borrow_mut() = Some(Closure::new(move |now: f64, info: JsValue| {
        // The next request comes first, so that an error costs one picture
        // and does not stop the measurement.
        if let Err(error) = again() {
            throw_later(&error);
        }
        let mut t = if precise {
            let info: FrameInfo = info.unchecked_into();
            info.capture_time()
                .map_or_else(|| info.media_time(), |t| t / 1000.0)
        } else {
            app.borrow().video.current_time()
        };
        // If the film has no time stamps, the clock of the page has to do.
        if precise && repeated > 5 {
            t = now / 1000.0;
        }
        if t == seen {
            repeated += 1;
            return;
        }
        seen = t;
        let result = app.borrow_mut().frame(t);
        if let Err(error) = result {
            throw_later(&error);
        }
        change_camera_if_blind(&app);
    }));
    next()
}

/// Reports an error in the console without interrupting anything.
fn throw_later(error: &JsValue) {
    let _ = js_sys::Promise::reject(error);
}

/// A computer can have several cameras, and often the first one looks at the
/// user. The one that sees the markers is the right one.
fn change_camera_if_blind(app: &Rc<RefCell<App>>) {
    let (window, camera) = {
        let mut app = app.borrow_mut();
        let now = app.time();
        if app.switching || app.camera_proved || now - app.searching_since < PATIENCE * 1000.0 {
            return;
        }
        app.searching_since = now;
        (app.window.clone(), app.camera.clone())
    };
    let app = Rc::clone(app);
    spawn_local(async move {
        if let Some(id) = camera::next(&window, &camera).await {
            open_camera(&app, Some(id));
        }
    });
}

impl App {
    /// Milliseconds since the page was opened.
    fn time(&self) -> f64 {
        self.window.performance().map_or(0.0, |p| p.now())
    }

    fn frame(&mut self, t: f64) -> Result<(), JsValue> {
        let (vw, vh) = (self.video.video_width(), self.video.video_height());
        if vw == 0 || vh == 0 {
            return Ok(());
        }
        let started = self.time();
        // Scale down to the working size, but never up.
        let longer = vw.max(vh);
        let limit = WIDTHS[self.size].min(longer);
        let (w, h) = (vw * limit / longer, vh * limit / longer);
        if (self.grabber_canvas.width(), self.grabber_canvas.height()) != (w, h) {
            self.grabber_canvas.set_width(w);
            self.grabber_canvas.set_height(h);
        }
        self.grabber
            .draw_image_with_html_video_element_and_dw_and_dh(
                &self.video,
                0.0,
                0.0,
                f64::from(w),
                f64::from(h),
            )?;
        let pixels = self
            .grabber
            .get_image_data(0.0, 0.0, f64::from(w), f64::from(h))?
            .data();

        if self.frames.is_multiple_of(15) || self.tracker.is_none() {
            let layout = self.layout()?;
            match &mut self.tracker {
                Some(tracker) => tracker.set_layout(layout),
                None => self.tracker = Some(Tracker::new(layout)),
            }
        }
        self.frames += 1;
        let Some(tracker) = &mut self.tracker else {
            return Ok(());
        };
        tracker.process(&pixels, w as usize, h as usize, t);
        let light = tracker.marker_light();
        if light != self.marker_light {
            self.marker_light = light;
            let v = (255.0 * light).round();
            for (i, id) in MARKERS.iter().enumerate() {
                let color = if i < 2 {
                    format!("rgb({v}, 0, {v})")
                } else {
                    format!("rgb(0, {v}, 0)")
                };
                let marker: HtmlElement = by_id(&self.document, id).unchecked_into();
                marker.style().set_property("background-color", &color)?;
            }
        }
        draw::view(
            &self.view_canvas,
            &self.view,
            tracker,
            &mut self.view_buffer,
        )?;
        if self.frames.is_multiple_of(3) {
            self.charts()?;
        }
        if self.frames.is_multiple_of(10) {
            self.report()?;
        }
        self.watch_load(started);
        Ok(())
    }

    /// Uses smaller pictures if the computer cannot keep up. A busy computer
    /// would also distort what is measured.
    fn watch_load(&mut self, started: f64) {
        let now = self.time();
        self.work += 0.03 * (now - started - self.work);
        self.interval += 0.03 * ((started - self.last_frame).min(200.0) - self.interval);
        self.last_frame = started;
        if self.frames > 45 && self.work > 0.4 * self.interval && self.size + 1 < WIDTHS.len() {
            self.size += 1;
            self.work = 0.0;
        }
    }

    fn charts(&mut self) -> Result<(), JsValue> {
        let tracker = self.tracker.as_ref();
        self.tracks.tracks(&self.window, tracker)?;
        self.matches.matches(&self.window, tracker)
    }

    /// Where the markers and the black box are on the page right now.
    fn layout(&mut self) -> Result<Layout, JsValue> {
        let rect = |id: &str| {
            let r = by_id(&self.document, id).get_bounding_client_rect();
            Rect::new(r.x(), r.y(), r.width(), r.height())
        };
        let markers = MARKERS.map(rect);
        let area = rect("box");
        let view = Rect::new(
            0.0,
            0.0,
            number(self.window.inner_width()?),
            number(self.window.inner_height()?),
        );
        // A cursor picture may have up to 128 pixels, larger ones are ignored.
        let size = (0.034 * view.w).clamp(48.0, 128.0).round() as u32;
        self.show_cursor(size)?;
        Ok(Layout {
            markers: markers.map(|m| Point::new(m.x + m.w / 2.0, m.y + m.h / 2.0)),
            marker_size: markers[0].w,
            area,
            cursor_diameter: f64::from(size) - 2.0,
            screen: self.screen(view).unwrap_or(view),
        })
    }

    /// The whole screen in page coordinates. The browser window may cover only
    /// a part of it.
    fn screen(&self, view: Rect) -> Option<Rect> {
        let screen = self.window.screen().ok()?;
        let origin = |name: &str| {
            js_sys::Reflect::get(&screen, &name.into())
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
        };
        let outer_w = number(self.window.outer_width().ok()?);
        let outer_h = number(self.window.outer_height().ok()?);
        let x = origin("availLeft")
            - number(self.window.screen_x().ok()?)
            - ((outer_w - view.w) / 2.0).max(0.0);
        let y =
            origin("availTop") - number(self.window.screen_y().ok()?) - (outer_h - view.h).max(0.0);
        let (w, h) = (
            f64::from(screen.width().ok()?),
            f64::from(screen.height().ok()?),
        );
        // Browsers disagree about these numbers when the page is zoomed. The
        // page itself is on the screen in any case, and what lies far outside
        // of it is not trusted.
        let left = x.clamp(-0.5 * view.w, 0.0);
        let top = y.clamp(-0.5 * view.h, 0.0);
        let right = (x + w).clamp(view.w, 1.5 * view.w);
        let bottom = (y + h).clamp(view.h, 1.2 * view.h);
        Some(Rect::new(left, top, right - left, bottom - top))
    }

    /// Turns the cursor of the operating system into a white disc. Drawing one
    /// on the page instead would measure the browser as well.
    fn show_cursor(&mut self, size: u32) -> Result<(), JsValue> {
        if size == self.cursor_size {
            return Ok(());
        }
        self.cursor_size = size;
        let canvas: HtmlCanvasElement = self.document.create_element("canvas")?.unchecked_into();
        canvas.set_width(size);
        canvas.set_height(size);
        let g = draw::context(&canvas);
        let r = f64::from(size) / 2.0;
        g.set_fill_style_str("#ffffff");
        g.arc(r, r, r - 1.0, 0.0, std::f64::consts::TAU)?;
        g.fill();
        let style = by_id(&self.document, "box")
            .unchecked_into::<HtmlElement>()
            .style();
        style.set_property(
            "cursor",
            &format!(
                "url({}) {} {}, crosshair",
                canvas.to_data_url()?,
                size / 2,
                size / 2
            ),
        )
    }

    fn instruct(&self, text: &str) {
        self.set_text("instruction", text);
    }

    fn set_text(&self, id: &str, text: &str) {
        let element = by_id(&self.document, id);
        if element.text_content().as_deref() != Some(text) {
            element.set_text_content(Some(text));
        }
    }

    /// Updates all texts.
    fn report(&mut self) -> Result<(), JsValue> {
        let Some(tracker) = &self.tracker else {
            return Ok(());
        };
        let status = tracker.status();
        if tracker.marker_positions().is_some() && !self.camera_proved {
            self.camera_proved = true;
            camera::remember(&self.window, &self.camera);
        }
        self.instruct(match status {
            Status::NoBox => {
                "Point the webcam at this screen, so that all four coloured squares are in its picture."
            }
            Status::NoCursor => "Move the cursor into this box.",
            Status::NoMovement => {
                "Now move the mouse left and right, about 10 cm, once per second."
            }
            Status::NoMouse => {
                "The cursor moves, but the webcam does not see the mouse. Turn the webcam or move the mouse until both are in its picture."
            }
            Status::Collecting(_) => "Good. Keep moving the mouse left and right.",
            Status::Unclear => {
                "The two movements do not match yet. Keep moving, and check in the camera picture that the orange square follows the mouse."
            }
            Status::Measured => "Measuring. The number below is updated every second.",
        });

        for (id, found) in [
            ("found-box", tracker.marker_positions().is_some()),
            ("found-cursor", tracker.cursor_position().is_some()),
            (
                "found-mouse",
                tracker
                    .mouse
                    .chosen()
                    .is_some_and(|p| p.visible(tracker.now())),
            ),
        ] {
            by_id(&self.document, id).set_class_name(if found { "found" } else { "" });
        }
        let (w, h) = tracker.size();
        self.set_text(
            "rate",
            &format!("{w} × {h}, {:.0} fps", 1000.0 / self.interval.max(1.0)),
        );

        let value = by_id(&self.document, "value");
        if let Some(last) = tracker.last() {
            let fresh = status == Status::Measured;
            value.set_class_name(if fresh { "" } else { "old" });
            let number = format!("{:.0} ", last.fit.delay * 1000.0);
            if let Some(text) = value.first_child()
                && text.node_value().as_deref() != Some(&number)
            {
                text.set_node_value(Some(&number));
            }
            let error = (2.0 * last.fit.error * 1000.0).max(1.0);
            let when = match status {
                Status::Measured => format!("over the last {:.0} seconds", last.window),
                _ => format!("measured {:.0} s ago", tracker.now() - last.t),
            };
            self.set_text("detail", &format!("± {error:.0} ms, {when}"));
        } else {
            value.set_class_name("empty");
            self.set_text(
                "detail",
                &match status {
                    Status::Collecting(part) => format!("Collecting data, {:.0} %", 100.0 * part),
                    _ => "No measurement yet".to_owned(),
                },
            );
        }
        let shutter = match tracker.shutter_error_limit() {
            Some(limit) if limit.abs() > 0.004 && tracker.last().is_some() => format!(
                "A webcam that reads its picture row by row makes this up to {:.0} ms too {}. Turn the webcam on its side to avoid that.",
                limit.abs() * 1000.0,
                if limit > 0.0 { "long" } else { "short" }
            ),
            _ => String::new(),
        };
        self.set_text("shutter", &shutter);
        Ok(())
    }
}

fn number(value: impl Into<JsValue>) -> f64 {
    value.into().as_f64().unwrap_or(0.0)
}
