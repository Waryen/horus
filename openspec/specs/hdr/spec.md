# hdr Specification

## Purpose

Keeps HDR10 sources in HDR through capture, frame generation and display, and maps them to SDR when the display is not in HDR mode.

## Requirements

### Requirement: Identify HDR sources
The system SHALL treat the source as HDR10 when the capture format identifies it as HDR, and SHALL let the user mark the source as HDR or SDR when the format does not say.

#### Scenario: Format identifies HDR
- **WHEN** the device delivers a 10-bit format tagged with the PQ transfer function
- **THEN** the source is treated as HDR10 without user action

#### Scenario: Format does not say
- **WHEN** the capture format does not identify the transfer function and the user turns on "Source is HDR"
- **THEN** the source is treated as HDR10

### Requirement: Show HDR on HDR displays
The system SHALL show an HDR10 source in HDR when Windows HDR is on for the monitor showing the video window.

#### Scenario: HDR display
- **WHEN** an HDR10 source is shown on a monitor with Windows HDR on
- **THEN** the video window presents the stream in HDR10

### Requirement: Map HDR to SDR on SDR displays
The system SHALL map an HDR10 source to SDR when Windows HDR is off for the monitor showing the video window, so the picture is not washed out or clipped.

#### Scenario: SDR display
- **WHEN** an HDR10 source is shown on a monitor with Windows HDR off
- **THEN** the video window shows a tone-mapped SDR image

#### Scenario: Window moved between monitors
- **WHEN** the video window moves from an HDR monitor to an SDR monitor
- **THEN** the system switches from HDR presentation to SDR mapping

### Requirement: Frame generation with HDR sources
The system SHALL support frame generation for HDR10 sources, and SHALL show real game frames at full source precision. Only generated frames MAY have reduced precision.

#### Scenario: HDR with x2
- **WHEN** an HDR10 30 fps source is shown at x2 on an HDR display
- **THEN** the output is 60 fps in HDR10 and every real game frame keeps its 10-bit precision

### Requirement: SDR sources stay SDR
The system SHALL show SDR sources as SDR on both HDR and SDR displays, without brightening or altering their colors.

#### Scenario: SDR source on an HDR display
- **WHEN** an SDR source is shown on a monitor with Windows HDR on
- **THEN** the stream appears with the same colors and brightness as SDR content in other Windows apps
