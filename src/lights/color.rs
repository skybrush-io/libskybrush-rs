//! Color keypoints of light programs.

use crate::colors::LinearRgba;

/// The number of frames per second in the durations of the bytecode. A frame
/// is 20 ms long.
pub(super) const FRAMES_PER_SECOND: f64 = 50.0;

/// The color of a light program at a time instant.
///
/// The colors are in linear sRGB with alpha. Between two keypoints, the color
/// changes linearly from the color of the first keypoint to the left color of
/// the second keypoint. A keypoint usually has a left color only if the color
/// changes abruptly at the keypoint. Before the first keypoint, the color is the left
/// color of the first keypoint. After the last keypoint, the color is the
/// color of the last keypoint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColorKeypoint {
    /// The time instant, in seconds from the start of the light program.
    pub time_sec: f64,
    /// The color from the time instant on.
    pub color: LinearRgba,
    /// The color right before the time instant. Needed only when the left
    /// color differs from `color`. `None` means that the left color is
    /// `color`.
    pub left_color: Option<LinearRgba>,
}

impl ColorKeypoint {
    /// Creates a keypoint where the color does not change abruptly.
    ///
    /// Use [`ColorKeypoint::with_left_color`] to create a keypoint where the
    /// color changes abruptly.
    ///
    /// # Arguments
    ///
    /// * `time_sec` - The time instant, in seconds.
    /// * `color` - The color from the time instant on.
    #[must_use]
    pub const fn new(time_sec: f64, color: LinearRgba) -> Self {
        Self {
            time_sec,
            color,
            left_color: None,
        }
    }

    /// Sets the color right before the time instant of the keypoint.
    ///
    /// The keypoint keeps the left color only if the left color differs from
    /// the color of the keypoint.
    ///
    /// # Arguments
    ///
    /// * `left_color` - The color right before the time instant.
    #[must_use]
    pub fn with_left_color(self, left_color: LinearRgba) -> Self {
        Self {
            left_color: (left_color != self.color).then_some(left_color),
            ..self
        }
    }

    /// The color right before the time instant of the keypoint.
    ///
    /// The color is the left color of the keypoint if the keypoint has one,
    /// and the color of the keypoint otherwise.
    #[must_use]
    pub fn effective_left_color(&self) -> LinearRgba {
        self.left_color.unwrap_or(self.color)
    }
}
