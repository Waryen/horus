# frame-generation Specification

## Purpose

Raises the frame rate of the shown stream by detecting the source game's real frame rate and generating extra frames between real ones, chosen as a multiplier.

## Requirements

### Requirement: Detect the source content frame rate
The system SHALL detect the real content frame rate of the stream by identifying repeated frames in the capture signal.

#### Scenario: 30 fps game in a 60 Hz signal
- **WHEN** the source delivers a 60 Hz signal in which each game frame appears twice
- **THEN** the detected game frame rate is 30 fps

#### Scenario: 60 fps game in a 60 Hz signal
- **WHEN** the source delivers a 60 Hz signal in which every frame is new
- **THEN** the detected game frame rate is 60 fps

#### Scenario: Static image
- **WHEN** the image does not change for several seconds, as in a paused menu
- **THEN** the detected game frame rate keeps its last value instead of dropping

### Requirement: Manual game frame rate override
The system SHALL let the user replace the detected game frame rate with a fixed value of 30, 40 or 60 fps, or return to automatic detection.

#### Scenario: Override set
- **WHEN** the user sets the game frame rate to 30 fps
- **THEN** frame generation treats the source as 30 fps regardless of detection

#### Scenario: Back to Auto
- **WHEN** the user sets the game frame rate back to Auto
- **THEN** frame generation uses the detected game frame rate again

### Requirement: Frame generation by multiplier
The system SHALL offer frame generation as a choice of Off, x2, x3 or x4, and SHALL NOT accept a free-form frame rate. With multiplier m, the output frame rate SHALL be the game frame rate times m.

#### Scenario: x2 on a 30 fps game
- **WHEN** the game frame rate is 30 fps and the user selects x2
- **THEN** the video window shows 60 frames per second, one generated frame between each pair of real game frames

#### Scenario: Off
- **WHEN** the user selects Off
- **THEN** no frames are generated and the stream is shown as captured

### Requirement: Offer only multipliers that fit the display
The system SHALL offer a multiplier only when the resulting output frame rate is no higher than the refresh rate of the monitor showing the video window. The output frame rate does not need to divide the refresh rate evenly.

#### Scenario: 60 Hz display
- **WHEN** the game frame rate is 30 fps and the video window is on a 60 Hz monitor
- **THEN** only Off and x2 are offered

#### Scenario: 144 Hz display
- **WHEN** the game frame rate is 30 fps and the video window is on a 144 Hz monitor
- **THEN** Off, x2, x3 and x4 are offered

#### Scenario: Video window moved to another monitor
- **WHEN** the video window moves to a monitor where the selected multiplier no longer fits
- **THEN** the system switches to the highest multiplier that fits and the control window shows the change

### Requirement: Real frames shown unchanged at even intervals
The system SHALL show every real game frame unchanged and SHALL space real and generated frames at even intervals of one over the output frame rate. When the refresh rate is not a multiple of the output frame rate, on-screen times follow the display's refresh cycles and MAY be uneven.

#### Scenario: Frame pacing at x2
- **WHEN** a 30 fps game is shown at x2
- **THEN** frames are presented about every 16.7 ms, alternating real and generated frames

### Requirement: Frame generation availability
The system SHALL show frame generation as unavailable, with the reason, when the GPU, driver or frame generation library does not support it, and SHALL keep as-is playback working.

#### Scenario: Unsupported GPU
- **WHEN** the app runs on a GPU older than NVIDIA Turing or a non-NVIDIA GPU
- **THEN** the frame generation choice is disabled with a message saying the GPU is not supported, and playback still works

#### Scenario: Library missing
- **WHEN** the frame generation library cannot be loaded
- **THEN** the frame generation choice is disabled with a message saying the library is missing, and playback still works

### Requirement: Recover from frame generation errors
The system SHALL turn frame generation off and keep the stream running when frame generation fails while streaming, and SHALL show the error in the control window.

#### Scenario: Runtime failure
- **WHEN** generating a frame fails while streaming
- **THEN** the stream continues without frame generation and the control window shows the error
