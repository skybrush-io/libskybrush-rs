//! Checks that the keypoints of light programs describe the colors of the
//! light player.
//!
//! The keypoint decoder executes the bytecode independently of the light
//! player. These tests play the programs with the player, and compare the
//! colors of the player with the keypoints at and between the keypoints. The
//! tests also encode the keypoints again, and check the keypoints of the new
//! light program the same way.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
#![allow(
    clippy::cast_precision_loss,
    reason = "the time instants of the tests fit into the mantissa of an f64"
)]

mod common;

use std::fs;

use common::oracle;
use common::random_lights::{Rng, raw_bytecode, structured_bytecode};
use skybrush::colors::{LinearRgba, RgbColor};
use skybrush::formats::binary::BinaryFile;
use skybrush::lights::{ColorKeypoint, LightPlayer, LightProgram, LightProgramError};

/// How long after the last keypoint the color is checked, in milliseconds.
const HOLD_CHECK_MSEC: u64 = 3_600_000;

/// Shows of the oracle whose light programs the decoder rejects, and the
/// errors. The light programs of these shows end with a stray byte instead of
/// the END command. The player stops at the stray byte.
const REJECTED_SHOWS: [(&str, LightProgramError); 2] = [
    (
        "basic_show_with_yaw.skyb",
        LightProgramError::UnknownCommand(0x5c),
    ),
    (
        "multiple_vertical_landing_segments.skyb",
        LightProgramError::UnknownCommand(0x5c),
    ),
];

/// The components of a color.
fn components(color: RgbColor) -> [u8; 3] {
    [color.red, color.green, color.blue]
}

/// The time instant of a keypoint, in milliseconds. The decoder gives time
/// instants at the frames of 20 ms.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the time instants of the keypoints are not negative, and fit into a u64"
)]
fn time_msec(keypoint: &ColorKeypoint) -> u64 {
    (keypoint.time_sec * 1000.0).round() as u64
}

/// The 8-bit color of a color in linear sRGB.
fn rgb_color(linear_color: LinearRgba) -> RgbColor {
    RgbColor::from_linear_rgba(linear_color)
}

/// Checks that the keypoints describe the colors of the player.
fn assert_keypoints_match_player(program: &LightProgram<'_>, keypoints: &[ColorKeypoint]) {
    let mut player = LightPlayer::new(program);

    // Before the first keypoint, the light program has the left color of the
    // first keypoint. A light program without keypoints is black.
    let mut checked_keypoints = Vec::new();
    match keypoints.first() {
        None => checked_keypoints.push(ColorKeypoint::new(0.0, RgbColor::BLACK.to_linear_rgba())),
        Some(first_keypoint) if first_keypoint.time_sec > 0.0 => {
            checked_keypoints.push(ColorKeypoint::new(
                0.0,
                first_keypoint.effective_left_color(),
            ));
        }
        Some(_) => {}
    }
    checked_keypoints.extend_from_slice(keypoints);

    for (keypoint, next_keypoint) in checked_keypoints.iter().zip(&checked_keypoints[1..]) {
        let start_msec = time_msec(keypoint);
        let end_msec = time_msec(next_keypoint);
        assert!(start_msec < end_msec, "{keypoints:?}");
        assert_eq!(
            player.color_at(start_msec),
            rgb_color(keypoint.color),
            "at {start_msec} ms"
        );

        // The player rounds the colors of fades towards zero
        for sample_msec in [
            start_msec + 1,
            u64::midpoint(start_msec, end_msec),
            end_msec - 1,
        ] {
            if sample_msec <= start_msec {
                continue;
            }
            let progress = (sample_msec - start_msec) as f64 / (end_msec - start_msec) as f64;
            let start_components = components(rgb_color(keypoint.color));
            let end_components = components(rgb_color(next_keypoint.effective_left_color()));
            let player_components = components(player.color_at(sample_msec));
            for channel in 0..3 {
                let start_component = f64::from(start_components[channel]);
                let expected_component = start_component
                    + (f64::from(end_components[channel]) - start_component) * progress;
                let difference = f64::from(player_components[channel]) - expected_component;
                assert!(
                    difference.abs() <= 1.0,
                    "at {sample_msec} ms: player {player_components:?}, expected channel \
                     {channel} = {expected_component}, keypoints {keypoint:?} {next_keypoint:?}"
                );
            }
        }
    }

    // The player ends at the last keypoint, and holds its color
    let last_keypoint = checked_keypoints.last().unwrap();
    let last_keypoint_msec = time_msec(last_keypoint);
    let last_color = rgb_color(last_keypoint.color);
    assert!(player.seek(last_keypoint_msec), "{keypoints:?}");
    assert_eq!(player.color_at(last_keypoint_msec), last_color);
    assert_eq!(
        player.color_at(last_keypoint_msec + HOLD_CHECK_MSEC),
        last_color
    );
}

/// Checks that the keypoints describe the colors of the player, and that the
/// keypoints still describe the colors of the player after they are encoded
/// and decoded again.
fn assert_keypoints_and_encoding_match_player(
    program: &LightProgram<'_>,
    keypoints: &[ColorKeypoint],
) {
    assert_keypoints_match_player(program, keypoints);

    let encoded_program = LightProgram::from_keypoints(keypoints).unwrap();
    let encoded_keypoints = encoded_program.to_keypoints().unwrap();
    assert_keypoints_match_player(program, &encoded_keypoints);
    assert_keypoints_match_player(&encoded_program, &encoded_keypoints);
}

/// Decodes random light programs, and checks the keypoints of the valid ones.
/// Returns the number of valid programs.
fn check_random_programs(
    case_count: usize,
    create_bytecode: impl Fn(&mut Rng) -> Vec<u8>,
) -> usize {
    let mut rng = Rng::new(0x5eed_cafe_f00d_beef);
    let mut valid_program_count = 0;
    for _ in 0..case_count {
        let program = LightProgram::from_vec(create_bytecode(&mut rng));
        if let Ok(keypoints) = program.to_keypoints() {
            assert_keypoints_and_encoding_match_player(&program, &keypoints);
            valid_program_count += 1;
        }
    }
    valid_program_count
}

#[test]
fn keypoints_of_random_programs_match_the_player() {
    let valid_program_count = check_random_programs(5000, structured_bytecode);
    assert!(valid_program_count > 1000, "{valid_program_count}");
}

#[test]
fn keypoints_of_random_bytes_match_the_player() {
    let valid_program_count = check_random_programs(20_000, raw_bytecode);
    assert!(valid_program_count > 1000, "{valid_program_count}");
}

#[test]
fn keypoints_of_the_shows_of_the_oracle_match_the_player() {
    let mut program_count = 0;
    for entry in fs::read_dir(oracle::path("format")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "skyb") {
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        let file = BinaryFile::new(&bytes).unwrap();
        let Some(program) = LightProgram::from_binary_file(&file).unwrap() else {
            continue;
        };
        let file_name = path.file_name().unwrap().to_str().unwrap();
        let expected_error = REJECTED_SHOWS
            .iter()
            .find(|(rejected_file_name, _)| *rejected_file_name == file_name)
            .map(|(_, error)| *error);
        match (program.to_keypoints(), expected_error) {
            (Ok(keypoints), None) => {
                assert_keypoints_and_encoding_match_player(&program, &keypoints);
            }
            (result, expected_error) => {
                assert_eq!(result.err(), expected_error, "{file_name}");
            }
        }
        program_count += 1;
    }
    assert!(program_count > 5, "{program_count}");
}
