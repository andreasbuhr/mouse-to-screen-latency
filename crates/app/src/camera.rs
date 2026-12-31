//! Opens a webcam without asking the user for more than the permission.

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    DomException, HtmlVideoElement, MediaDeviceInfo, MediaDeviceKind, MediaStream,
    MediaStreamConstraints, MediaStreamTrack, MediaStreamTrackState, PermissionState,
    PermissionStatus, Window,
};

const REMEMBERED: &str = "camera";

/// The camera that saw the markers last time, kept in this browser only.
pub fn remembered(window: &Window) -> Option<String> {
    window.local_storage().ok()??.get_item(REMEMBERED).ok()?
}

pub fn remember(window: &Window, id: &str) {
    if let Ok(Some(storage)) = window.local_storage() {
        // Without storage the search starts anew next time, that is all.
        let _ = storage.set_item(REMEMBERED, id);
    }
}

/// Starts the camera with the given id, or whichever the browser offers, and
/// returns the id of the camera that runs.
pub async fn open(
    window: &Window,
    video: &HtmlVideoElement,
    id: Option<&str>,
) -> Result<String, JsValue> {
    close(video);
    let settings = js_sys::Object::new();
    let ideal = |value: JsValue| -> Result<JsValue, JsValue> {
        let object = js_sys::Object::new();
        js_sys::Reflect::set(&object, &"ideal".into(), &value)?;
        Ok(object.into())
    };
    // More pictures per second matter more than more pixels.
    js_sys::Reflect::set(&settings, &"width".into(), &ideal(1280.into())?)?;
    js_sys::Reflect::set(&settings, &"height".into(), &ideal(720.into())?)?;
    js_sys::Reflect::set(&settings, &"frameRate".into(), &ideal(60.into())?)?;
    if let Some(id) = id {
        js_sys::Reflect::set(&settings, &"deviceId".into(), &ideal(id.into())?)?;
    }
    let constraints = MediaStreamConstraints::new();
    constraints.set_video(&settings);

    // Missing on pages that were not loaded over https.
    let devices = window
        .navigator()
        .media_devices()
        .map_err(|_| JsValue::from_str("insecure"))?;
    if devices.is_undefined() {
        return Err("insecure".into());
    }
    let stream: MediaStream =
        JsFuture::from(devices.get_user_media_with_constraints(&constraints)?)
            .await?
            .unchecked_into();
    video.set_src_object(Some(&stream));
    // Autoplay is on. A play() that gets interrupted by the next camera
    // reports an error that means nothing.
    if let Ok(promise) = video.play() {
        let _ = JsFuture::from(promise).await;
    }
    let track: MediaStreamTrack = stream.get_video_tracks().get(0).unchecked_into();
    Ok(track.get_settings().get_device_id().unwrap_or_default())
}

/// False if no camera was opened or if it was unplugged.
pub fn is_live(video: &HtmlVideoElement) -> bool {
    video.src_object().is_some_and(|stream| {
        stream.get_tracks().iter().any(|track| {
            track.unchecked_into::<MediaStreamTrack>().ready_state() == MediaStreamTrackState::Live
        })
    })
}

pub fn close(video: &HtmlVideoElement) {
    if let Some(stream) = video.src_object() {
        for track in stream.get_tracks().iter() {
            track.unchecked_into::<MediaStreamTrack>().stop();
        }
    }
    video.set_src_object(None);
}

/// The next camera to try, if there is one that can be opened without asking
/// the user again.
pub async fn next(window: &Window, current: &str) -> Option<String> {
    let query = js_sys::Object::new();
    js_sys::Reflect::set(&query, &"name".into(), &"camera".into()).ok()?;
    let promise = window.navigator().permissions().ok()?.query(&query).ok()?;
    let status: PermissionStatus = JsFuture::from(promise).await.ok()?.unchecked_into();
    if status.state() != PermissionState::Granted {
        return None;
    }
    let promise = window
        .navigator()
        .media_devices()
        .ok()?
        .enumerate_devices()
        .ok()?;
    let ids: Vec<String> = js_sys::Array::from(&JsFuture::from(promise).await.ok()?)
        .iter()
        .map(|d| d.unchecked_into::<MediaDeviceInfo>())
        .filter(|d| d.kind() == MediaDeviceKind::Videoinput)
        .map(|d| d.device_id())
        .collect();
    let at = ids.iter().position(|id| id == current).map_or(0, |i| i + 1);
    let next = ids.get(at % ids.len().max(1))?;
    (next != current && !next.is_empty()).then(|| next.clone())
}

/// Tells the user what is wrong and what to do.
pub fn explain(error: &JsValue) -> &'static str {
    if error.as_string().as_deref() == Some("insecure") {
        return "The browser gives access to the webcam only over https.";
    }
    let name = error
        .dyn_ref::<DomException>()
        .map(DomException::name)
        .unwrap_or_default();
    match name.as_str() {
        "NotAllowedError" => {
            "Please allow this page to use the webcam, then reload it. The pictures stay on this computer."
        }
        "NotFoundError" => "No webcam found. Plug one in, the measurement then starts by itself.",
        "NotReadableError" | "AbortError" => {
            "The webcam does not respond. Another program may be using it; close that program."
        }
        _ => "The webcam could not be started. Plug it in again or reload the page.",
    }
}
