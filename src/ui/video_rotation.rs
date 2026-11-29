//! Apply the rotation tag of phone videos on GTK < 4.16.
//!
//! Phones record portrait video as landscape frames plus a display-matrix
//! rotation. GTK 4.16 and newer apply it in the GStreamer media backend; GTK
//! 4.14 (Ubuntu 24.04) does not, so portrait clips play sideways there.

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};

/// Clockwise rotation the viewer has to apply itself, or 0.
pub(super) fn needed_rotation(path: &str) -> u32 {
    if gtk::major_version() > 4 || gtk::minor_version() >= 16 {
        return 0;
    }
    let Ok(out) = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream_side_data=rotation:stream_tags=rotate",
            "-of",
            "json",
            path,
        ])
        .output()
    else {
        return 0;
    };
    if !out.status.success() {
        return 0;
    }
    serde_json::from_slice(&out.stdout)
        .map(|json| clockwise_from_ffprobe(&json))
        .unwrap_or(0)
}

/// Clockwise display rotation (0/90/180/270) from `ffprobe -of json` output.
/// The display matrix `rotation` is counter-clockwise; the legacy `rotate`
/// tag is clockwise.
pub(super) fn clockwise_from_ffprobe(json: &serde_json::Value) -> u32 {
    let stream = &json["streams"][0];
    let from_matrix = stream["side_data_list"].as_array().and_then(|list| {
        list.iter()
            .find_map(|item| item["rotation"].as_f64())
            .map(|ccw| -ccw)
    });
    let from_tag = || {
        stream["tags"]["rotate"]
            .as_str()
            .and_then(|s| s.trim().parse::<f64>().ok())
    };
    let Some(degrees) = from_matrix.or_else(from_tag) else {
        return 0;
    };
    let quarter = (degrees / 90.0).round() as i64;
    (quarter.rem_euclid(4) * 90) as u32
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct RotatedPaintable {
        pub inner: RefCell<Option<gdk::Paintable>>,
        pub degrees: Cell<u32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RotatedPaintable {
        const NAME: &'static str = "LineGtkRotatedPaintable";
        type Type = super::RotatedPaintable;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for RotatedPaintable {}

    impl RotatedPaintable {
        fn swaps(&self) -> bool {
            self.degrees.get() % 180 == 90
        }
    }

    impl PaintableImpl for RotatedPaintable {
        fn intrinsic_width(&self) -> i32 {
            self.inner.borrow().as_ref().map_or(0, |p| {
                if self.swaps() {
                    p.intrinsic_height()
                } else {
                    p.intrinsic_width()
                }
            })
        }

        fn intrinsic_height(&self) -> i32 {
            self.inner.borrow().as_ref().map_or(0, |p| {
                if self.swaps() {
                    p.intrinsic_width()
                } else {
                    p.intrinsic_height()
                }
            })
        }

        fn intrinsic_aspect_ratio(&self) -> f64 {
            let ratio = self
                .inner
                .borrow()
                .as_ref()
                .map_or(0.0, |p| p.intrinsic_aspect_ratio());
            if self.swaps() && ratio > 0.0 {
                1.0 / ratio
            } else {
                ratio
            }
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let Some(inner) = self.inner.borrow().clone() else {
                return;
            };
            let Some(snapshot) = snapshot.downcast_ref::<gtk::Snapshot>() else {
                inner.snapshot(snapshot, width, height);
                return;
            };
            let (w, h) = (width as f32, height as f32);
            snapshot.save();
            match self.degrees.get() {
                90 => {
                    snapshot.translate(&graphene::Point::new(w, 0.0));
                    snapshot.rotate(90.0);
                    inner.snapshot(snapshot, height, width);
                }
                180 => {
                    snapshot.translate(&graphene::Point::new(w, h));
                    snapshot.rotate(180.0);
                    inner.snapshot(snapshot, width, height);
                }
                270 => {
                    snapshot.translate(&graphene::Point::new(0.0, h));
                    snapshot.rotate(270.0);
                    inner.snapshot(snapshot, height, width);
                }
                _ => inner.snapshot(snapshot, width, height),
            }
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct RotatedPaintable(ObjectSubclass<imp::RotatedPaintable>)
        @implements gdk::Paintable;
}

impl RotatedPaintable {
    /// Draw `inner` rotated clockwise by `degrees` (90, 180 or 270).
    pub(super) fn new(inner: &impl IsA<gdk::Paintable>, degrees: u32) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().degrees.set(degrees);
        let inner = inner.clone().upcast::<gdk::Paintable>();
        let weak = obj.downgrade();
        inner.connect_invalidate_contents(move |_| {
            if let Some(obj) = weak.upgrade() {
                obj.invalidate_contents();
            }
        });
        let weak = obj.downgrade();
        inner.connect_invalidate_size(move |_| {
            if let Some(obj) = weak.upgrade() {
                obj.invalidate_size();
            }
        });
        obj.imp().inner.replace(Some(inner));
        obj
    }
}

#[cfg(test)]
mod tests {
    use super::clockwise_from_ffprobe;
    use serde_json::json;

    #[test]
    fn display_matrix_rotation_is_counter_clockwise() {
        // Typical portrait phone clip: ffprobe reports rotation -90.
        let probe = json!({"streams": [{"side_data_list": [
            {"side_data_type": "Display Matrix", "rotation": -90}
        ]}]});
        assert_eq!(clockwise_from_ffprobe(&probe), 90);
        let probe = json!({"streams": [{"side_data_list": [{"rotation": 90}]}]});
        assert_eq!(clockwise_from_ffprobe(&probe), 270);
        let probe = json!({"streams": [{"side_data_list": [{"rotation": 180.0}]}]});
        assert_eq!(clockwise_from_ffprobe(&probe), 180);
    }

    #[test]
    fn legacy_rotate_tag_is_clockwise_and_missing_data_is_zero() {
        let probe = json!({"streams": [{"tags": {"rotate": "90"}}]});
        assert_eq!(clockwise_from_ffprobe(&probe), 90);
        assert_eq!(clockwise_from_ffprobe(&json!({"streams": [{}]})), 0);
        assert_eq!(clockwise_from_ffprobe(&json!({})), 0);
        let probe = json!({"streams": [{"side_data_list": [{"side_data_type": "x"}]}]});
        assert_eq!(clockwise_from_ffprobe(&probe), 0);
    }
}
