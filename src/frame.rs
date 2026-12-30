//! GNOME Shell 51 bridge. GI treats Clutter's destination array as input,
//! so GJS cannot read the pixels back. Return an owned GBytes instead.
//! The stage and Clutter symbols belong to the hosting Shell process.
mod protocol;

use glib::{ffi, gobject_ffi as gobject, translate::IntoGlibPtr};
use std::ptr;

#[repr(C)]
struct Rectangle {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

unsafe extern "C" {
    fn clutter_stage_get_type() -> ffi::GType;
    fn clutter_stage_get_capture_final_size(
        stage: *mut gobject::GObject,
        rect: *mut Rectangle,
        width: *mut i32,
        height: *mut i32,
        scale: *mut f32,
    ) -> ffi::gboolean;
    fn clutter_stage_paint_to_buffer(
        stage: *mut gobject::GObject,
        rect: *const Rectangle,
        scale: f32,
        data: *mut u8,
        stride: i32,
        format: u32,
        color_state: *mut std::ffi::c_void,
        flags: u32,
        error: *mut *mut ffi::GError,
    ) -> ffi::gboolean;
}

// Same native premultiplied Cairo format and cursor policy as Shell.Screenshot.
const ARGB32_NATIVE: u32 = if cfg!(target_endian = "little") {
    179
} else {
    211
};
const NO_CURSORS: u32 = 1;

/// # Safety
/// GI supplies a live GObject on the Shell main thread. The caller owns
/// the returned GBytes, or receives null on failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn a5_capture_frame(
    stage: *mut gobject::GObject,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> *mut ffi::GBytes {
    let mut rect = Rectangle {
        x,
        y,
        width,
        height,
    };
    let (mut w, mut h, mut scale) = (0, 0, 0.);
    if width <= 0
        || height <= 0
        || stage.is_null()
        || unsafe {
            gobject::g_type_check_instance_is_a(stage.cast(), clutter_stage_get_type()) == 0
                || clutter_stage_get_capture_final_size(
                    stage, &mut rect, &mut w, &mut h, &mut scale,
                ) == 0
        }
        || !protocol::valid_size(w, h)
    {
        return ptr::null_mut();
    }

    let mut bytes = vec![0; 12 + (w * h * 4) as usize];
    bytes[..4].copy_from_slice(protocol::TAG);
    bytes[4..8].copy_from_slice(&w.to_le_bytes());
    bytes[8..12].copy_from_slice(&h.to_le_bytes());
    // The buffer is zeroed for any unpainted pixels. Clutter supplies both
    // the required pixel dimensions and the scale for this exact rectangle.
    if unsafe {
        clutter_stage_paint_to_buffer(
            stage,
            &rect,
            scale,
            bytes[12..].as_mut_ptr(),
            w * 4,
            ARGB32_NATIVE,
            ptr::null_mut(),
            NO_CURSORS,
            ptr::null_mut(),
        )
    } == 0
    {
        return ptr::null_mut();
    }
    glib::Bytes::from_owned(bytes).into_glib_ptr()
}
