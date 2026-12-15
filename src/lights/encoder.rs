//! Encoder that converts color keypoints into the bytecode of a light program.
//!
//! The encoder rounds the time instants of the keypoints to the 20 ms frames
//! of the bytecode, and the colors of the keypoints to 8-bit colors.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use super::color::{ColorKeypoint, FRAMES_PER_SECOND};
use super::{LightProgram, LightProgramError, opcodes};
use crate::colors::RgbColor;

/// The opcodes of the variants of a command that sets a color or fades to a
/// color. The variants for shades of gray, black and white are shorter.
struct ColorOpcodes {
    /// The opcode of the variant with an RGB color.
    rgb: u8,
    /// The opcode of the variant with a shade of gray.
    gray: u8,
    /// The opcode of the variant for black.
    black: u8,
    /// The opcode of the variant for white.
    white: u8,
}

/// The opcodes of the commands that set a color.
const SET_OPCODES: ColorOpcodes = ColorOpcodes {
    rgb: opcodes::SET_COLOR,
    gray: opcodes::SET_GRAY,
    black: opcodes::SET_BLACK,
    white: opcodes::SET_WHITE,
};

/// The opcodes of the commands that fade to a color.
const FADE_OPCODES: ColorOpcodes = ColorOpcodes {
    rgb: opcodes::FADE_TO_COLOR,
    gray: opcodes::FADE_TO_GRAY,
    black: opcodes::FADE_TO_BLACK,
    white: opcodes::FADE_TO_WHITE,
};

/// The index of the frame nearest to the given time instant.
///
/// A time instant halfway between two frames is rounded to the later frame.
/// Time instants beyond the range of `u64` give `u64::MAX`.
///
/// # Arguments
///
/// * `time_sec` - The time instant, in seconds. Not negative and finite.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the time instant is not negative, and `as` saturates"
)]
fn nearest_frame(time_sec: f64) -> u64 {
    libm::round(time_sec * FRAMES_PER_SECOND) as u64
}

/// Writer that collects the bytecode of a light program.
///
/// The hold of a color is not written until the color changes. A single
/// command represents the entire hold.
#[derive(Default)]
struct BytecodeWriter {
    /// The bytecode collected so far.
    bytecode: Vec<u8>,
    /// The index of the current frame.
    current_frame: u64,
    /// The color at the current frame. `None` means that no color was added
    /// yet.
    current_color: Option<RgbColor>,
    /// The index of the frame where the hold that is not written yet starts.
    hold_start_frame: u64,
    /// Whether the color changes abruptly at the start of the hold.
    hold_starts_with_step: bool,
}

impl BytecodeWriter {
    /// Adds a color that the light program reaches at the given frame.
    ///
    /// The color changes abruptly if the given frame is the current frame.
    /// Otherwise the light program fades to the color. The caller adds the
    /// colors in the order of their frames.
    ///
    /// # Errors
    ///
    /// Returns an error if a duration does not fit into 32 bits, or if memory
    /// could not be allocated.
    fn add_color(&mut self, frame: u64, color: RgbColor) -> Result<(), LightProgramError> {
        if self.current_color != Some(color) {
            self.write_hold()?;
            if frame > self.current_frame {
                self.write_color_command(&FADE_OPCODES, color)?;
                self.write_duration_frames(frame - self.current_frame)?;
                self.hold_start_frame = frame;
            } else {
                self.hold_starts_with_step = true;
            }
        }

        self.current_color = Some(color);
        self.current_frame = frame;
        Ok(())
    }

    /// Ends the light program and returns the bytecode.
    ///
    /// # Errors
    ///
    /// Returns an error if the duration of the last hold does not fit into 32
    /// bits, or if memory could not be allocated.
    fn finish(mut self) -> Result<Vec<u8>, LightProgramError> {
        self.write_hold()?;
        self.write_bytes(&[opcodes::END])?;
        Ok(self.bytecode)
    }

    /// Writes the hold that ends at the current frame.
    ///
    /// # Errors
    ///
    /// Returns an error if the duration of the hold does not fit into 32
    /// bits, or if memory could not be allocated.
    fn write_hold(&mut self) -> Result<(), LightProgramError> {
        let duration_frames = self.current_frame - self.hold_start_frame;

        match self.current_color {
            Some(color) if self.hold_starts_with_step => {
                self.write_color_command(&SET_OPCODES, color)?;
                self.write_duration_frames(duration_frames)?;
            }
            _ if duration_frames > 0 => {
                self.write_bytes(&[opcodes::SLEEP])?;
                self.write_duration_frames(duration_frames)?;
            }
            _ => {}
        }

        self.hold_start_frame = self.current_frame;
        self.hold_starts_with_step = false;
        Ok(())
    }

    /// Writes a command and the color after the command.
    ///
    /// The shorter variant of the command is written for shades of gray,
    /// black and white.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn write_color_command(
        &mut self,
        color_opcodes: &ColorOpcodes,
        color: RgbColor,
    ) -> Result<(), LightProgramError> {
        let RgbColor { red, green, blue } = color;
        match color {
            RgbColor::BLACK => self.write_bytes(&[color_opcodes.black]),
            RgbColor::WHITE => self.write_bytes(&[color_opcodes.white]),
            _ if red == green && green == blue => self.write_bytes(&[color_opcodes.gray, red]),
            _ => self.write_bytes(&[color_opcodes.rgb, red, green, blue]),
        }
    }

    /// Writes a duration in frames.
    ///
    /// The duration is a varint. The bytes contain seven bits each, and the
    /// least significant bits come first.
    ///
    /// # Errors
    ///
    /// Returns an error if the duration does not fit into 32 bits, or if
    /// memory could not be allocated.
    fn write_duration_frames(&mut self, duration_frames: u64) -> Result<(), LightProgramError> {
        let mut remaining_bits =
            u32::try_from(duration_frames).map_err(|_| LightProgramError::DurationTooLong)?;

        loop {
            // Take the lowest seven bits, and mark the byte if more follow
            let [lowest_byte, ..] = remaining_bits.to_le_bytes();
            let seven_bits = lowest_byte & 0x7f;
            remaining_bits >>= 7;
            if remaining_bits == 0 {
                return self.write_bytes(&[seven_bits]);
            }
            self.write_bytes(&[seven_bits | 0x80])?;
        }
    }

    /// Appends bytes to the bytecode.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), LightProgramError> {
        self.bytecode.try_reserve(bytes.len())?;
        self.bytecode.extend_from_slice(bytes);
        Ok(())
    }
}

impl LightProgram<'static> {
    /// Encodes color keypoints into a light program.
    ///
    /// The bytecode contains no loops. The time instants of the keypoints are
    /// rounded to the nearest frame of 20 ms, and keypoints at the same frame
    /// are merged. A keypoint without a left color does not change the color
    /// abruptly. The colors are rounded to the nearest 8-bit colors. A
    /// color that is not opaque is shown over black. Before the first
    /// keypoint, the light program holds the left color of the first
    /// keypoint.
    ///
    /// # Arguments
    ///
    /// * `keypoints` - The keypoints, sorted by time.
    ///
    /// # Examples
    ///
    /// ```
    /// use skybrush::colors::LinearRgba;
    /// use skybrush::lights::{ColorKeypoint, LightProgram};
    ///
    /// // Red for 1 s (50 frames of 20 ms), then a fade to blue in 1 s
    /// let red = LinearRgba::new(1.0, 0.0, 0.0, 1.0);
    /// let blue = LinearRgba::new(0.0, 0.0, 1.0, 1.0);
    /// let program = LightProgram::from_keypoints(&[
    ///     ColorKeypoint::new(0.0, red),
    ///     ColorKeypoint::new(1.0, red),
    ///     ColorKeypoint::new(2.0, blue),
    /// ])?;
    /// assert_eq!(program.bytes(), [0x04, 255, 0, 0, 50, 0x08, 0, 0, 255, 50, 0x00]);
    /// # Ok::<(), skybrush::lights::LightProgramError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if a keypoint has a negative or non-finite time
    /// instant, if the keypoints are not sorted by time, if the light program
    /// contains a duration that does not fit into 32 bits, or if memory could
    /// not be allocated.
    pub fn from_keypoints(keypoints: &[ColorKeypoint]) -> Result<Self, LightProgramError> {
        // Check the time instants before the rounding to frames hides
        // unsorted keypoints
        if !keypoints
            .iter()
            .all(|keypoint| keypoint.time_sec.is_finite() && keypoint.time_sec >= 0.0)
        {
            return Err(LightProgramError::InvalidKeypointTime);
        }
        if !keypoints
            .is_sorted_by(|keypoint, next_keypoint| keypoint.time_sec <= next_keypoint.time_sec)
        {
            return Err(LightProgramError::UnsortedKeypoints);
        }

        // Hold the left color of the first keypoint from frame zero
        let mut writer = BytecodeWriter::default();
        if let Some(first_keypoint) = keypoints.first() {
            writer.add_color(
                0,
                RgbColor::from_linear_rgba(first_keypoint.effective_left_color()),
            )?;
        }

        // Each group of keypoints at the same frame ends one fade or hold,
        // and may start a step
        let keypoint_groups = keypoints.chunk_by(|keypoint, next_keypoint| {
            nearest_frame(keypoint.time_sec) == nearest_frame(next_keypoint.time_sec)
        });
        for keypoint_group in keypoint_groups {
            if let (Some(first_keypoint), Some(last_keypoint)) =
                (keypoint_group.first(), keypoint_group.last())
            {
                let frame = nearest_frame(first_keypoint.time_sec);
                let left_color = first_keypoint.effective_left_color();
                writer.add_color(frame, RgbColor::from_linear_rgba(left_color))?;
                writer.add_color(frame, RgbColor::from_linear_rgba(last_keypoint.color))?;
            }
        }

        Ok(Self {
            bytes: Cow::Owned(writer.finish()?),
        })
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use core::fmt::Write;

    use super::*;
    use crate::colors::LinearRgba;

    const BLACK: RgbColor = RgbColor::BLACK;
    const WHITE: RgbColor = RgbColor::WHITE;
    const RED: RgbColor = RgbColor::new(255, 0, 0);
    const BLUE: RgbColor = RgbColor::new(0, 0, 255);
    const GRAY: RgbColor = RgbColor::new(64, 64, 64);

    /// Encodes keypoints given by the time instant, the left color and the
    /// color of each keypoint. Returns the bytecode in hexadecimal format.
    fn encode(keypoint_tuples: &[(f64, RgbColor, RgbColor)]) -> Result<String, LightProgramError> {
        let keypoints: Vec<ColorKeypoint> = keypoint_tuples
            .iter()
            .map(|&(time_sec, left_color, color)| {
                ColorKeypoint::new(time_sec, color.to_linear_rgba())
                    .with_left_color(left_color.to_linear_rgba())
            })
            .collect();
        encode_linear(&keypoints)
    }

    /// Encodes keypoints with colors in linear sRGB. Returns the bytecode in
    /// hexadecimal format.
    fn encode_linear(keypoints: &[ColorKeypoint]) -> Result<String, LightProgramError> {
        let program = LightProgram::from_keypoints(keypoints)?;
        let mut hex_bytecode = String::new();
        for byte in program.bytes() {
            write!(hex_bytecode, "{byte:02x}").unwrap();
        }
        Ok(hex_bytecode)
    }

    #[test]
    fn test_no_keypoints() {
        assert_eq!(encode(&[]).unwrap(), "00");
    }

    #[test]
    fn test_steps() {
        assert_eq!(
            encode(&[
                (0.0, RED, RED),
                (1.0, RED, BLACK),
                (2.0, BLACK, WHITE),
                (3.0, WHITE, GRAY),
                (4.0, GRAY, GRAY),
            ])
            .unwrap(),
            "04ff000032 0632 0732 054032 00".replace(' ', "")
        );
    }

    #[test]
    fn test_fades() {
        assert_eq!(
            encode(&[
                (0.0, RED, RED),
                (1.0, BLACK, BLACK),
                (2.0, WHITE, WHITE),
                (3.0, GRAY, GRAY),
                (4.0, BLUE, BLUE),
            ])
            .unwrap(),
            "04ff000000 0a32 0b32 094032 080000ff32 00".replace(' ', "")
        );
    }

    #[test]
    fn test_holds_are_merged() {
        // After a step and after a fade
        assert_eq!(
            encode(&[
                (0.0, RED, RED),
                (1.0, RED, RED),
                (2.0, RED, RED),
                (3.0, BLUE, BLUE),
                (4.0, BLUE, BLUE),
                (5.0, BLUE, BLUE),
            ])
            .unwrap(),
            "04ff000064 080000ff32 0264 00".replace(' ', "")
        );
    }

    #[test]
    fn test_step_after_fade() {
        assert_eq!(
            encode(&[(0.0, BLACK, BLACK), (1.0, RED, BLUE), (2.0, WHITE, WHITE)]).unwrap(),
            "0600 08ff000032 040000ff00 0b32 00".replace(' ', "")
        );
    }

    #[test]
    fn test_left_color_of_first_keypoint_is_held_before_it() {
        assert_eq!(
            encode(&[(1.0, RED, BLUE), (2.0, BLUE, BLUE)]).unwrap(),
            "04ff000032 040000ff32 00".replace(' ', "")
        );
        assert_eq!(
            encode(&[(1.0, RED, RED), (2.0, BLUE, BLUE)]).unwrap(),
            "04ff000032 080000ff32 00".replace(' ', "")
        );
    }

    #[test]
    fn test_keypoints_at_same_frame_are_merged() {
        assert_eq!(
            encode(&[
                (0.0, RED, RED),
                (1.0, RED, WHITE),
                (1.0, GRAY, BLUE),
                (2.0, BLUE, BLUE)
            ]),
            encode(&[(0.0, RED, RED), (1.0, RED, BLUE), (2.0, BLUE, BLUE)]),
        );
    }

    #[test]
    fn test_time_instants_are_rounded_to_nearest_frame() {
        assert_eq!(
            encode(&[
                (0.0, RED, RED),
                (1.009, BLACK, BLACK),
                (1.991, WHITE, WHITE)
            ]),
            encode(&[(0.0, RED, RED), (1.0, BLACK, BLACK), (2.0, WHITE, WHITE)]),
        );

        // Keypoints that are rounded to the same frame are merged
        assert_eq!(
            encode(&[(0.0, RED, RED), (1.011, RED, BLUE), (1.029, GRAY, WHITE)]),
            encode(&[(0.0, RED, RED), (1.02, RED, WHITE)]),
        );
    }

    #[test]
    fn test_translucent_colors_are_shown_over_black() {
        let half_red = LinearRgba::new(1.0, 0.0, 0.0, 0.5);
        let opaque_half_red = LinearRgba::new(0.5, 0.0, 0.0, 1.0);
        assert_eq!(
            encode_linear(&[ColorKeypoint::new(0.0, half_red)]),
            encode_linear(&[ColorKeypoint::new(0.0, opaque_half_red)]),
        );
    }

    #[test]
    fn test_long_durations() {
        for (duration_frames, expected_hex_duration) in
            [(127, "7f"), (128, "8001"), (u32::MAX, "ffffffff0f")]
        {
            let duration_sec = f64::from(duration_frames) / FRAMES_PER_SECOND;
            assert_eq!(
                encode(&[(0.0, RED, RED), (duration_sec, BLACK, BLACK)]).unwrap(),
                format!("04ff000000 0a{expected_hex_duration} 00").replace(' ', "")
            );
        }

        let too_long_duration_sec = (f64::from(u32::MAX) + 1.0) / FRAMES_PER_SECOND;
        assert_eq!(
            encode(&[(0.0, RED, RED), (too_long_duration_sec, BLACK, BLACK)]),
            Err(LightProgramError::DurationTooLong)
        );
    }

    #[test]
    fn test_rejects_unsorted_keypoints() {
        // Also when the keypoints are rounded to the same frame
        for later_time_sec in [0.0, 0.019] {
            assert_eq!(
                encode(&[(0.021, RED, RED), (later_time_sec, BLUE, BLUE)]),
                Err(LightProgramError::UnsortedKeypoints)
            );
        }
    }

    #[test]
    fn test_rejects_invalid_time_instants() {
        for time_sec in [-0.02, f64::NAN, f64::INFINITY] {
            assert_eq!(
                encode(&[(0.0, RED, RED), (time_sec, BLUE, BLUE)]),
                Err(LightProgramError::InvalidKeypointTime)
            );
        }
    }

    #[test]
    fn test_keypoints_survive_round_trip() {
        let [black, red, white, gray, blue] =
            [BLACK, RED, WHITE, GRAY, BLUE].map(RgbColor::to_linear_rgba);
        let keypoints = [
            ColorKeypoint::new(0.0, black),
            ColorKeypoint::new(1.0, red),
            ColorKeypoint::new(6.0, white).with_left_color(red),
            ColorKeypoint::new(6.02, blue).with_left_color(gray),
            ColorKeypoint::new(20.0, blue),
        ];

        let program = LightProgram::from_keypoints(&keypoints).unwrap();

        assert_eq!(program.to_keypoints().unwrap(), keypoints);
    }
}
