# control-panel Specification

## Purpose

Gives the user one small window to choose the source, its settings and the frame generation multiplier, and to see live stats about the stream.

## Requirements

### Requirement: Control window settings
The control window SHALL provide these settings: device, capture mode, game frame rate (Auto, 30, 40, 60), "Source is HDR" when the format does not identify it, frame generation (Off and the offered multipliers), a Start/Stop button and a Fullscreen button.

#### Scenario: Window opened
- **WHEN** the app starts
- **THEN** the control window shows every listed setting, with choices that are not available yet disabled

### Requirement: Start and stop the stream
The control window SHALL let the user stop the running stream, and start the stream of the selected device and capture mode without choosing them again. Start SHALL be disabled while no connected device and reported mode are selected.

#### Scenario: Start a restored source
- **WHEN** the app starts with the saved device and mode selected and the user clicks Start
- **THEN** the stream starts

#### Scenario: Stop
- **WHEN** the user clicks Stop while streaming
- **THEN** the stream stops and the button reads Start

#### Scenario: Nothing to start
- **WHEN** no capture mode is selected
- **THEN** Start is disabled

### Requirement: Only valid choices are selectable
The control window SHALL present every setting as a choice from a list or a toggle, and SHALL NOT offer a free-form number input.

#### Scenario: Choosing a multiplier
- **WHEN** the user opens the frame generation setting
- **THEN** only Off and the multipliers that fit the current display are selectable

#### Scenario: Choosing a capture mode
- **WHEN** the user opens the capture mode setting
- **THEN** only the modes the selected device reports are selectable

### Requirement: Output shown read-only
The control window SHALL show the output frame rate and resolution as read-only values derived from the game frame rate, the multiplier and the video window size.

#### Scenario: Output updates
- **WHEN** the game frame rate is 30 fps and the user selects x2
- **THEN** the control window shows an output frame rate of 60 fps

### Requirement: Live stats
The control window SHALL show live stats at least once per second while streaming: capture frame rate, detected game frame rate, output frame rate, estimated added latency in milliseconds, and how many generated frames were replaced by a repeated frame.

#### Scenario: Streaming with frame generation
- **WHEN** a 30 fps game in a 60 Hz signal is shown at x2
- **THEN** the stats show about 60 fps captured, 30 fps game, 60 fps output, a latency estimate, and the repeated-frame count

#### Scenario: Not streaming
- **WHEN** no stream is running
- **THEN** the stats show no values

### Requirement: Errors shown in the control window
The control window SHALL show errors from capture, playback and frame generation as readable messages, and SHALL clear each one when its cause is resolved.

#### Scenario: Error resolved
- **WHEN** a device disconnect error is shown and the device is reconnected and the stream is started again
- **THEN** the error is cleared

### Requirement: Settings persist
The system SHALL save the settings and restore them on the next start, except for fullscreen, which SHALL start off.

#### Scenario: Restart
- **WHEN** the user sets x2 and a 30 fps override, closes the app and starts it again
- **THEN** the frame generation setting is x2 and the game frame rate is 30 fps, as long as x2 fits the current display

#### Scenario: Saved multiplier no longer fits
- **WHEN** the saved multiplier does not fit the current display on start
- **THEN** the highest multiplier that fits is selected
