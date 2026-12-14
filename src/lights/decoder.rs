//! Decoder that converts the bytecode of a light program into color keypoints.
//!
//! The decoder converts the frames of the bytecode to seconds, and the 8-bit
//! colors of the bytecode to opaque colors in linear sRGB.
//!
//! The decoder executes the bytecode in a single pass, independently of the
//! [`LightPlayer`](super::LightPlayer). The player executes one command at a
//! time with fixed-size state, since the memory of a flight controller cannot
//! hold the keypoints of a whole light program. The decoder gives the same
//! colors as the player.
//!
//! The player executes malformed bytecode as well as it can, since it runs on
//! the drone during a show. The decoder is strict instead. It rejects every
//! light program that the player would not play to its end as written.

use alloc::vec::Vec;

use super::color::{ColorKeypoint, FRAMES_PER_SECOND};
use super::{LightProgram, LightProgramError, opcodes};
use crate::colors::RgbColor;
use crate::parsing::{VarintError, decode_varuint32};

/// The largest number of commands that the decoder executes. Nested loops can
/// make a few bytes of bytecode run practically forever.
pub const MAX_COMMAND_COUNT: usize = 1_000_000;

/// The deepest nesting of loops that the light player supports. The player
/// stops the light program at the start of a deeper loop.
pub(super) const MAX_LOOP_DEPTH: usize = 4;

/// Reader that extracts commands and their arguments from a bytecode.
struct BytecodeReader<'a> {
    /// The bytecode to read.
    bytecode: &'a [u8],
    /// The index of the next byte to read.
    position: usize,
}

impl<'a> BytecodeReader<'a> {
    /// Creates a reader at the start of the given bytecode.
    fn new(bytecode: &'a [u8]) -> Self {
        Self {
            bytecode,
            position: 0,
        }
    }

    /// Whether the reader has read every byte of the bytecode.
    fn is_at_end(&self) -> bool {
        self.position >= self.bytecode.len()
    }

    /// Reads the next byte.
    ///
    /// # Errors
    ///
    /// Returns an error if the bytecode has no more bytes.
    fn read_byte(&mut self) -> Result<u8, LightProgramError> {
        let byte = *self
            .bytecode
            .get(self.position)
            .ok_or(LightProgramError::Truncated)?;
        self.position += 1;
        Ok(byte)
    }

    /// Reads the three components of an RGB color.
    ///
    /// # Errors
    ///
    /// Returns an error if the bytecode ends within the color.
    fn read_color(&mut self) -> Result<RgbColor, LightProgramError> {
        Ok(RgbColor::new(
            self.read_byte()?,
            self.read_byte()?,
            self.read_byte()?,
        ))
    }

    /// Reads a shade of gray. A single byte gives all the components.
    ///
    /// # Errors
    ///
    /// Returns an error if the bytecode has no more bytes.
    fn read_gray(&mut self) -> Result<RgbColor, LightProgramError> {
        let gray_value = self.read_byte()?;
        Ok(RgbColor::new(gray_value, gray_value, gray_value))
    }

    /// Reads a duration or a time instant in frames.
    ///
    /// The value is a varint of at most 32 bits, like in the light player.
    ///
    /// # Errors
    ///
    /// Returns an error if the bytecode ends within the varint, or if the
    /// value does not fit into 32 bits. The player clamps such values.
    fn read_duration_frames(&mut self) -> Result<u64, LightProgramError> {
        let remaining_bytes = self.bytecode.get(self.position..).unwrap_or_default();
        match decode_varuint32(remaining_bytes) {
            Ok((duration_frames, byte_count)) => {
                self.position += byte_count;
                Ok(u64::from(duration_frames))
            }
            Err(VarintError::Truncated) => Err(LightProgramError::Truncated),
            Err(VarintError::Overflow { .. }) => Err(LightProgramError::DurationTooLong),
        }
    }
}

/// Loop that is being executed.
struct ActiveLoop {
    /// The index of the first byte of the loop body in the bytecode.
    body_position: usize,
    /// The number of iterations left, including the current iteration. Zero
    /// represents an infinite loop.
    remaining_iterations: u8,
    /// The index of the frame where the current iteration started.
    iteration_start_frame: u64,
}

impl ActiveLoop {
    /// Creates a loop at the start of its first iteration.
    fn new(body_position: usize, iteration_count: u8, start_frame: u64) -> Self {
        Self {
            body_position,
            remaining_iterations: iteration_count,
            iteration_start_frame: start_frame,
        }
    }

    /// Whether the loop repeats forever.
    fn is_infinite(&self) -> bool {
        self.remaining_iterations == 0
    }
}

/// State of the lights during the execution of a light program.
#[derive(Default)]
struct LightState {
    /// The index of the current frame.
    current_frame: u64,
    /// The current color. Light programs start from black.
    current_color: RgbColor,
    /// Whether the lights were fading right before the current frame.
    is_fading: bool,
    /// The keypoints collected so far.
    keypoints: Vec<ColorKeypoint>,
    /// The index of the frame of the last keypoint. `None` means that no
    /// keypoint was added yet.
    last_keypoint_frame: Option<u64>,
}

/// The time instant of the given frame, in seconds.
///
/// # Arguments
///
/// * `frame` - The index of the frame.
#[expect(
    clippy::cast_precision_loss,
    reason = "a light program executes too few commands to reach 2^53 frames"
)]
fn frame_time_sec(frame: u64) -> f64 {
    frame as f64 / FRAMES_PER_SECOND
}

impl LightState {
    /// Adds a keypoint with the current color at the current frame.
    ///
    /// The keypoint is merged with the last keypoint if both are at the same
    /// frame.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn add_keypoint(&mut self) -> Result<(), LightProgramError> {
        let linear_color = self.current_color.to_linear_rgba();
        let is_at_last_keypoint_frame = self.last_keypoint_frame == Some(self.current_frame);
        match self.keypoints.last_mut() {
            Some(last_keypoint) if is_at_last_keypoint_frame => {
                *last_keypoint = ColorKeypoint::new(last_keypoint.time_sec, linear_color)
                    .with_left_color(last_keypoint.effective_left_color());
            }
            last_keypoint => {
                // Without a fade, the color of the last keypoint is held
                let left_color = match last_keypoint {
                    Some(last_keypoint) if !self.is_fading => last_keypoint.color,
                    _ => linear_color,
                };
                self.keypoints.try_reserve(1)?;
                self.keypoints.push(
                    ColorKeypoint::new(frame_time_sec(self.current_frame), linear_color)
                        .with_left_color(left_color),
                );
                self.last_keypoint_frame = Some(self.current_frame);
            }
        }
        Ok(())
    }

    /// Sets the color abruptly, and holds the color for the given number of
    /// frames.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn set_color(
        &mut self,
        color: RgbColor,
        duration_frames: u64,
    ) -> Result<(), LightProgramError> {
        self.current_color = color;
        self.is_fading = false;
        self.add_keypoint()?;
        self.current_frame = self.current_frame.saturating_add(duration_frames);
        Ok(())
    }

    /// Fades from the current color to the given color in the given number
    /// of frames.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn fade_to(&mut self, color: RgbColor, duration_frames: u64) -> Result<(), LightProgramError> {
        if !self.is_fading {
            self.add_keypoint()?;
            self.is_fading = true;
        }

        self.current_frame = self.current_frame.saturating_add(duration_frames);
        self.current_color = color;
        self.add_keypoint()
    }

    /// Holds the current color until the given frame.
    ///
    /// The function does not wait if the given frame is in the past.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn hold_until(&mut self, frame: u64) -> Result<(), LightProgramError> {
        self.current_frame = self.current_frame.max(frame);
        self.is_fading = false;
        self.add_keypoint()
    }

    /// Ends the light program and returns the keypoints.
    ///
    /// # Errors
    ///
    /// Returns an error if memory could not be allocated.
    fn finish(mut self) -> Result<Vec<ColorKeypoint>, LightProgramError> {
        // The last command may hold the color after the last keypoint
        if self.current_frame > self.last_keypoint_frame.unwrap_or(0) {
            self.add_keypoint()?;
        }

        Ok(self.keypoints)
    }
}

impl LightProgram<'_> {
    /// Decodes the light program into color keypoints.
    ///
    /// The keypoints are sorted by time, and there is at most one keypoint at
    /// each time instant. The time instants are at the 20 ms frames of the
    /// bytecode. The colors are opaque. A light program that sets no colors has
    /// no keypoints. The END command at the end of the bytecode is optional,
    /// and bytes after the END command are ignored.
    ///
    /// Within a fade, the light player rounds the components of the color
    /// towards zero. A component of a color of the player may be lower by
    /// up to 1/255 than the linear interpolation between the keypoints.
    ///
    /// # Examples
    ///
    /// ```
    /// use skybrush::colors::LinearRgba;
    /// use skybrush::lights::{ColorKeypoint, LightProgram};
    ///
    /// // Red for 1 s (50 frames of 20 ms), then a fade to blue in 1 s
    /// let program = LightProgram::from_buffer(&[0x04, 255, 0, 0, 50, 0x08, 0, 0, 255, 50, 0x00]);
    /// let red = LinearRgba::new(1.0, 0.0, 0.0, 1.0);
    /// let blue = LinearRgba::new(0.0, 0.0, 1.0, 1.0);
    /// assert_eq!(
    ///     program.to_keypoints()?,
    ///     [
    ///         ColorKeypoint::new(0.0, red),
    ///         ColorKeypoint::new(1.0, red),
    ///         ColorKeypoint::new(2.0, blue),
    ///     ]
    /// );
    /// # Ok::<(), skybrush::lights::LightProgramError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if the bytecode is truncated, or if it contains an
    /// unknown command, a duration that does not fit into 32 bits, loops
    /// nested too deep or an infinite loop. Deprecated commands that set pyro
    /// channels are unknown commands. Returns an error too if the light program
    /// executes more than [`MAX_COMMAND_COUNT`] commands, or if memory could
    /// not be allocated.
    pub fn to_keypoints(&self) -> Result<Vec<ColorKeypoint>, LightProgramError> {
        let mut reader = BytecodeReader::new(self.bytes());
        let mut light_state = LightState::default();
        let mut active_loops: Vec<ActiveLoop> = Vec::new();
        active_loops.try_reserve_exact(MAX_LOOP_DEPTH)?;
        let mut command_count = 0;

        while !reader.is_at_end() {
            // Stop light programs that run practically forever
            command_count += 1;
            if command_count > MAX_COMMAND_COUNT {
                return Err(LightProgramError::TooManyCommands);
            }

            // Execute the next command
            match reader.read_byte()? {
                opcodes::END => return light_state.finish(),
                opcodes::NOP => {}
                opcodes::SLEEP => {
                    let duration_frames = reader.read_duration_frames()?;
                    light_state
                        .hold_until(light_state.current_frame.saturating_add(duration_frames))?;
                }
                opcodes::WAIT_UNTIL => light_state.hold_until(reader.read_duration_frames()?)?,
                opcodes::SET_COLOR => {
                    light_state.set_color(reader.read_color()?, reader.read_duration_frames()?)?;
                }
                opcodes::SET_GRAY => {
                    light_state.set_color(reader.read_gray()?, reader.read_duration_frames()?)?;
                }
                opcodes::SET_BLACK => {
                    light_state.set_color(RgbColor::BLACK, reader.read_duration_frames()?)?;
                }
                opcodes::SET_WHITE => {
                    light_state.set_color(RgbColor::WHITE, reader.read_duration_frames()?)?;
                }
                opcodes::FADE_TO_COLOR => {
                    light_state.fade_to(reader.read_color()?, reader.read_duration_frames()?)?;
                }
                opcodes::FADE_TO_GRAY => {
                    light_state.fade_to(reader.read_gray()?, reader.read_duration_frames()?)?;
                }
                opcodes::FADE_TO_BLACK => {
                    light_state.fade_to(RgbColor::BLACK, reader.read_duration_frames()?)?;
                }
                opcodes::FADE_TO_WHITE => {
                    light_state.fade_to(RgbColor::WHITE, reader.read_duration_frames()?)?;
                }
                opcodes::LOOP_BEGIN => {
                    let iteration_count = reader.read_byte()?;
                    if active_loops.len() >= MAX_LOOP_DEPTH {
                        return Err(LightProgramError::TooManyNestedLoops);
                    }
                    active_loops.push(ActiveLoop::new(
                        reader.position,
                        iteration_count,
                        light_state.current_frame,
                    ));
                }
                opcodes::LOOP_END => {
                    // A loop end without a loop is ignored
                    if let Some(active_loop) = active_loops.last_mut() {
                        if active_loop.is_infinite() {
                            return Err(LightProgramError::InfiniteLoop);
                        }

                        // Repeating an iteration that takes no time has no
                        // effect
                        if active_loop.remaining_iterations > 1
                            && active_loop.iteration_start_frame < light_state.current_frame
                        {
                            active_loop.remaining_iterations -= 1;
                            active_loop.iteration_start_frame = light_state.current_frame;
                            reader.position = active_loop.body_position;
                        } else {
                            active_loops.pop();
                        }
                    }
                }
                // The player stops at unknown commands, pyro commands included
                opcode => return Err(LightProgramError::UnknownCommand(opcode)),
            }
        }

        // The END command is optional, but not within a loop
        if active_loops.is_empty() {
            light_state.finish()
        } else {
            Err(LightProgramError::Truncated)
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;

    use super::*;

    const BLACK: RgbColor = RgbColor::BLACK;
    const WHITE: RgbColor = RgbColor::WHITE;
    const RED: RgbColor = RgbColor::new(255, 0, 0);
    const BLUE: RgbColor = RgbColor::new(0, 0, 255);

    /// Decodes a light program given in hexadecimal format, and returns the
    /// keypoints.
    fn decode(hex_bytecode: &str) -> Result<Vec<ColorKeypoint>, LightProgramError> {
        let hex_digits: String = hex_bytecode.split_whitespace().collect();
        let bytecode: Vec<u8> = (0..hex_digits.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex_digits[index..index + 2], 16).unwrap())
            .collect();
        LightProgram::from_vec(bytecode).to_keypoints()
    }

    /// Decodes a valid light program given in hexadecimal format. Returns the
    /// time instant, the effective left color and the color of each keypoint.
    /// The colors are converted back to 8-bit colors.
    fn decode_keypoints(hex_bytecode: &str) -> Vec<(f64, RgbColor, RgbColor)> {
        decode(hex_bytecode)
            .unwrap()
            .into_iter()
            .map(|keypoint| {
                (
                    keypoint.time_sec,
                    RgbColor::from_linear_rgba(keypoint.effective_left_color()),
                    RgbColor::from_linear_rgba(keypoint.color),
                )
            })
            .collect()
    }

    /// The time instant of the last keypoint of a valid light program given
    /// in hexadecimal format.
    fn last_time_sec(hex_bytecode: &str) -> f64 {
        decode(hex_bytecode).unwrap().last().unwrap().time_sec
    }

    #[test]
    fn test_set_commands() {
        for (command, expected_color) in [
            ("04 0a141e 00", RgbColor::new(10, 20, 30)),
            ("05 80 00", RgbColor::new(128, 128, 128)),
            ("06 00", BLACK),
            ("07 00", WHITE),
        ] {
            assert_eq!(
                decode_keypoints(&format!("08 ff0000 32 {command} 02 32 00")),
                [
                    (0.0, BLACK, BLACK),
                    (1.0, RED, expected_color),
                    (2.0, expected_color, expected_color),
                ]
            );
        }
    }

    #[test]
    fn test_fade_commands() {
        for (command, expected_color) in [
            ("08 0a141e 32", RgbColor::new(10, 20, 30)),
            ("09 80 32", RgbColor::new(128, 128, 128)),
            ("0a 32", BLACK),
            ("0b 32", WHITE),
        ] {
            assert_eq!(
                decode_keypoints(&format!("04 ff0000 00 {command} 00")),
                [(0.0, RED, RED), (1.0, expected_color, expected_color)]
            );
        }
    }

    #[test]
    fn test_color_is_held_between_set_commands() {
        assert_eq!(
            decode_keypoints("04 ff0000 32 04 0000ff 32 00"),
            [(0.0, RED, RED), (1.0, RED, BLUE), (2.0, BLUE, BLUE)]
        );
    }

    #[test]
    fn test_only_steps_have_left_colors() {
        let left_colors: Vec<Option<RgbColor>> =
            decode("04 ff0000 32 08 0000ff 32 04 ff0000 32 00")
                .unwrap()
                .into_iter()
                .map(|keypoint| keypoint.left_color.map(RgbColor::from_linear_rgba))
                .collect();
        assert_eq!(left_colors, [None, None, Some(BLUE), None]);
    }

    #[test]
    fn test_color_is_held_before_fade() {
        assert_eq!(
            decode_keypoints("04 ff0000 32 08 0000ff 32 00"),
            [(0.0, RED, RED), (1.0, RED, RED), (2.0, BLUE, BLUE)]
        );
    }

    #[test]
    fn test_fade_of_zero_duration_is_a_step() {
        assert_eq!(
            decode_keypoints("04 ff0000 32 08 0000ff 00 02 32 00"),
            [(0.0, RED, RED), (1.0, RED, BLUE), (2.0, BLUE, BLUE)]
        );
    }

    #[test]
    fn test_first_keypoint_with_several_colors() {
        assert_eq!(
            decode_keypoints("04 ff0000 00 04 0000ff 32 00"),
            [(0.0, RED, BLUE), (1.0, BLUE, BLUE)]
        );
    }

    #[test]
    fn test_light_program_is_black_before_first_keypoint() {
        assert_eq!(
            decode_keypoints("02 32 04 ff0000 32 00"),
            [(1.0, BLACK, RED), (2.0, RED, RED)]
        );
    }

    #[test]
    fn test_wait_until() {
        assert_eq!(
            decode_keypoints("04 ff0000 00 03 32 08 0000ff 32 00"),
            [(0.0, RED, RED), (1.0, RED, RED), (2.0, BLUE, BLUE)]
        );

        // A time instant in the past does not wait
        assert_eq!(
            decode_keypoints("04 ff0000 00 02 32 03 0a 00"),
            [(0.0, RED, RED), (1.0, RED, RED)]
        );
    }

    #[test]
    fn test_nop_commands_do_not_interrupt_fades() {
        assert_eq!(
            decode_keypoints("01 08 ff0000 32 01 08 0000ff 32 01 00"),
            decode_keypoints("08 ff0000 32 08 0000ff 32 00")
        );
    }

    #[test]
    fn test_programs_without_colors() {
        for hex_bytecode in ["", "00", "01 00", "0c 02 0d 00"] {
            assert_eq!(decode_keypoints(hex_bytecode), []);
        }
    }

    #[test]
    fn test_end_command() {
        let expected_keypoints = [(0.0, BLACK, BLACK), (1.0, RED, RED)];

        // With, without, and with invalid bytes after the command
        for hex_bytecode in ["08 ff0000 32 00", "08 ff0000 32", "08 ff0000 32 00 40"] {
            assert_eq!(decode_keypoints(hex_bytecode), expected_keypoints);
        }
    }

    #[test]
    fn test_durations() {
        assert_eq!(last_time_sec("02 01"), 0.02);
        assert_eq!(last_time_sec("02 7f"), 2.54);
        assert_eq!(last_time_sec("02 8001"), 2.56);
        assert_eq!(last_time_sec("02 ffff03"), 1_310.7);
        assert_eq!(last_time_sec("02 ffffffff0f"), f64::from(u32::MAX) / 50.0);
        assert_eq!(last_time_sec("02 8180808000"), 0.02);
    }

    #[test]
    fn test_rejects_durations_beyond_32_bits() {
        // The second varint fits into 32 bits, but it has more than five bytes
        for hex_bytecode in ["02 8080808010", "02 818080808000"] {
            assert_eq!(
                decode(hex_bytecode),
                Err(LightProgramError::DurationTooLong)
            );
        }
    }

    #[test]
    fn test_loop() {
        assert_eq!(
            decode_keypoints("0c 02 04 ff0000 32 04 0000ff 32 0d 00"),
            [
                (0.0, RED, RED),
                (1.0, RED, BLUE),
                (2.0, BLUE, RED),
                (3.0, RED, BLUE),
                (4.0, BLUE, BLUE),
            ]
        );
    }

    #[test]
    fn test_nested_loops() {
        assert_eq!(last_time_sec("0c 03 0c 02 02 32 0d 0b 32 0d 00"), 9.0);
        assert_eq!(last_time_sec("0c 02 02 32 0d 08 ff0000 32 00"), 3.0);
    }

    #[test]
    fn test_loops_without_duration_end_early() {
        let hex_bytecode = format!(
            "{} 04 ff0000 00 {} 02 32 00",
            "0c ff".repeat(MAX_LOOP_DEPTH),
            "0d".repeat(MAX_LOOP_DEPTH)
        );
        assert_eq!(
            decode_keypoints(&hex_bytecode),
            [(0.0, RED, RED), (1.0, RED, RED)]
        );
    }

    #[test]
    fn test_end_of_loop_without_loop_is_ignored() {
        assert_eq!(last_time_sec("02 32 0d 02 32 00"), 2.0);
    }

    #[test]
    fn test_end_command_in_loop() {
        assert_eq!(last_time_sec("0c 00 02 32 00 0d 00"), 1.0);
        assert_eq!(last_time_sec("0c 02 02 32 00"), 1.0);
    }

    #[test]
    fn test_rejects_infinite_loops() {
        for hex_bytecode in [
            "0c 00 04 ff0000 32 0d 00",
            "0c 00 01 0d 00",
            "0c 02 0c 00 02 32 0d 0d 00",
        ] {
            assert_eq!(decode(hex_bytecode), Err(LightProgramError::InfiniteLoop));
        }
    }

    #[test]
    fn test_rejects_loops_nested_too_deep() {
        let nested_loops = |loop_count: usize| {
            format!(
                "{} 02 32 {}",
                "0c 01".repeat(loop_count),
                "0d".repeat(loop_count)
            )
        };

        // Loops after each other are not nested
        assert_eq!(last_time_sec(&nested_loops(MAX_LOOP_DEPTH).repeat(2)), 2.0);
        assert_eq!(
            decode(&nested_loops(MAX_LOOP_DEPTH + 1)),
            Err(LightProgramError::TooManyNestedLoops)
        );
    }

    #[test]
    fn test_rejects_too_many_commands() {
        assert_eq!(
            decode("0c ff 0c ff 0c ff 02 01 0d 0d 0d 00"),
            Err(LightProgramError::TooManyCommands)
        );
    }

    #[test]
    fn test_rejects_unknown_commands() {
        // Pyro commands (0x14 and 0x15) are unknown too
        for opcode in [
            0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x40, 0xff,
        ] {
            assert_eq!(
                decode(&format!("04 ff0000 32 {opcode:02x} 00 00")),
                Err(LightProgramError::UnknownCommand(opcode))
            );
        }
    }

    #[test]
    fn test_rejects_truncated_bytecode() {
        for hex_bytecode in [
            "02",
            "02 80",
            "03",
            "04",
            "04 ff00",
            "04 ff0000",
            "05",
            "08 ff0000 80",
            "0c",
            "0c 02 01",
        ] {
            assert_eq!(decode(hex_bytecode), Err(LightProgramError::Truncated));
        }
    }
}
