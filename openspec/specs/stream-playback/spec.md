# stream-playback Specification

## Purpose

Shows the captured stream in its own video window, windowed or fullscreen, with the device's audio kept in sync with the picture.

## Requirements

### Requirement: Separate video window
The system SHALL show the stream in a video window separate from the control window, and SHALL keep the control window free of video content.

#### Scenario: Stream started
- **WHEN** the user selects a device and capture mode
- **THEN** the stream appears in the video window and the control window keeps showing only settings and stats

### Requirement: Show the stream unmodified when no enhancement is enabled
The system SHALL show every captured frame without changing its content when frame generation is off.

#### Scenario: Frame generation off
- **WHEN** frame generation is off and the source delivers 60 frames per second
- **THEN** the video window shows the captured frames in order, with no frames generated

### Requirement: Scale to the window size
The system SHALL scale the stream to fit the video window while keeping the source aspect ratio, filling unused space with black bars.

#### Scenario: Window resized
- **WHEN** the user resizes the video window
- **THEN** the stream scales to the new size and keeps its aspect ratio

#### Scenario: Aspect ratio mismatch
- **WHEN** a 16:9 stream is shown in a 16:10 window
- **THEN** the stream fills the window width and black bars fill the remaining height

### Requirement: Fullscreen toggle
The system SHALL let the user switch the video window between windowed and fullscreen on its current monitor, from the control window and with the F11 key in the video window. Escape SHALL leave fullscreen.

#### Scenario: Enter fullscreen from the control window
- **WHEN** the user clicks Fullscreen in the control window
- **THEN** the video window covers its whole monitor without borders

#### Scenario: Toggle with F11
- **WHEN** the video window has focus and the user presses F11
- **THEN** the video window toggles between windowed and fullscreen

#### Scenario: Leave fullscreen with Escape
- **WHEN** the video window is fullscreen and the user presses Escape
- **THEN** the video window returns to its previous windowed size and position

### Requirement: Audio plays in sync with video
The system SHALL play the device's audio on the default audio output device, delayed to match the current video delay, so audio and video stay in sync within 20 ms.

#### Scenario: Frame generation adds delay
- **WHEN** frame generation is turned on and the video delay increases
- **THEN** the audio delay increases by the same amount and stays in sync with the video

#### Scenario: Settings change
- **WHEN** the user changes the capture mode, game frame rate or multiplier
- **THEN** audio and video are back in sync within one second of the change

### Requirement: Closing windows
The system SHALL stop capture and exit when the control window is closed. Closing the video window SHALL stop the stream without exiting the app.

#### Scenario: Video window closed
- **WHEN** the user closes the video window
- **THEN** capture stops, the control window stays open, and starting the stream again reopens the video window

#### Scenario: Control window closed
- **WHEN** the user closes the control window
- **THEN** capture stops and the app exits
