# Changelog

All notable changes to this crate are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this crate adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-12-15

### Added

- `LightProgram::to_keypoints()` decodes a light program into
  `ColorKeypoint`s, and `LightProgram::from_keypoints()` encodes keypoints
  into a light program without loops.
- `RgbColor::to_linear_rgba()` and `RgbColor::from_linear_rgba()` convert
  between 8-bit colors and `LinearRgba` colors.
- `colors::LinearRgba` is a color in linear sRGB with alpha, with `f32`
  components. The type is an alias of a type of the `palette` crate. The
  crate depends on `palette` now, and `palette` is part of the public API.

### Fixed

- An RTH plan block with a scale factor of zero is an empty plan, like a
  trajectory block with a scale factor of zero: `RthPlan` ignores its points
  and entries, even if they are malformed, and lands in place at any time.
  It used to apply the scale as-is, which moved every target point to the
  origin.

## [0.1.1] - 2026-10-30

Feature parity with version 6.0.4 of the C library.

### Fixed

- `TrajectoryBuilder::move_to_in_time()` holds the position for the given
  duration when the target is the current position, like
  `hold_position_for()`. It used to fail when the acceleration was limited,
  as it divided the direction of the move by its zero length, and to split
  the hold into halves otherwise.

## [0.1.0] - 2026-10-29

The first release: a rewrite of the C library libskybrush 6.0.2 in Rust,
with the fixes made to the C library since then.

### Added

- Reading show files: trajectories, light programs, yaw control, events,
  return-to-home plans, the setup of light control from the ground station,
  and the metadata of the show.
- Players of the components, the statistics of trajectories, the trajectory
  builder, cuts and landings, and the trajectories of RTH plan entries.
- Time axes, screenplays and the show controller.

<!-- Links to the tags; cargo-release updates them (see release.toml) -->
[Unreleased]: https://github.com/skybrush-io/libskybrush-rs/compare/0.2.0...HEAD
[0.2.0]: https://github.com/skybrush-io/libskybrush-rs/releases/tag/0.2.0
[0.1.1]: https://github.com/skybrush-io/libskybrush-rs/releases/tag/0.1.1
[0.1.0]: https://github.com/skybrush-io/libskybrush-rs/releases/tag/0.1.0
