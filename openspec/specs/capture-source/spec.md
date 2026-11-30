# capture-source Specification

## Purpose

Lets the user choose a connected capture device and one of its capture modes, and delivers that device's video and audio to the rest of the app.

## Requirements

### Requirement: List capture devices
The system SHALL list every connected video capture device that Windows exposes as a camera-class (UVC) device, by its friendly name.

#### Scenario: Device connected
- **WHEN** an Elgato Game Capture 4K S is connected and the control window opens
- **THEN** the device list includes the device by its friendly name

#### Scenario: No device connected
- **WHEN** no capture device is connected
- **THEN** the device list is empty and the control window shows that no capture device was found

#### Scenario: Device plugged in while running
- **WHEN** a capture device is connected while the app is running
- **THEN** the device list updates to include it without restarting the app

### Requirement: Select a capture mode from the device's reported modes
The system SHALL offer only the capture modes (resolution and frame rate) that the selected device reports, and SHALL NOT accept a free-form resolution or frame rate.

#### Scenario: Modes listed
- **WHEN** the user selects a device that reports 3840x2160 at 60 fps and 1920x1080 at 60 fps
- **THEN** exactly those modes are offered for selection

#### Scenario: Mode applied
- **WHEN** the user selects the 1920x1080 at 60 fps mode
- **THEN** the system captures frames at 1920x1080 at 60 fps

### Requirement: Capture the device's audio with its video
The system SHALL capture the audio stream of the selected device together with its video.

#### Scenario: Device has audio
- **WHEN** capture starts on a device that provides an audio stream
- **THEN** the system receives that device's audio while capturing its video

#### Scenario: Device has no audio
- **WHEN** capture starts on a device without an audio stream
- **THEN** video capture runs and the control window shows that no audio is available

### Requirement: Report capture loss
The system SHALL stop the stream and show an error in the control window when the capture device disconnects or stops delivering frames, without closing the app.

#### Scenario: Device unplugged during capture
- **WHEN** the capture device is unplugged while streaming
- **THEN** the video window stops updating, the control window shows that the device was disconnected, and the app keeps running

#### Scenario: Device reconnected
- **WHEN** the same device is reconnected after a disconnect
- **THEN** the user can select it again and resume capture without restarting the app

### Requirement: Remember the last source
The system SHALL remember the last selected device and capture mode, and SHALL select them again on the next start when the device is connected and still reports that mode.

#### Scenario: Same device on next start
- **WHEN** the app starts and the previously used device is connected and still reports the saved mode
- **THEN** that device and mode are selected

#### Scenario: Saved mode no longer available
- **WHEN** the app starts and the previously used device no longer reports the saved mode
- **THEN** no mode is selected and the user picks one from the reported modes
