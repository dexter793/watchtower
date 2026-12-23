# WatchTower

A light Windows app for watching and recording network security cameras. Made for Uniview cameras, and works with any camera that supports RTSP or ONVIF.

## Install

1. Download [WatchTower-Setup.exe](https://github.com/dexter793/watchtower/releases/latest/download/WatchTower-Setup.exe).
2. Open it. Windows may say it does not know the publisher: choose **More info**, then **Run anyway**.

To update, download the newer setup file and open it. Cameras, settings and recordings stay.

## Add the cameras

1. Choose **Find my cameras**. The computer must use the same network as the cameras.
2. Pick a camera, type its user name and password, and choose **Connect**.
3. When its picture appears, give it a name and choose **Add camera**.

Cameras with two lenses and recorders (NVR or DVR) work too: connect once and WatchTower lists all its cameras to add together.

To update later, open **Settings** and choose **Check for updates**.

EZVIZ cameras: the user name is `admin` and the password is the verification code on the camera's label. RTSP may need to be turned on in the EZVIZ app.

## What it does

- Live grid that uses each camera's small stream; full quality loads when you open one camera
- Every camera reconnects by itself, without touching the others
- Recording without quality loss: on request, on movement, or all the time, with size and age limits
- Timeline playback with speed control, and MP4 clips
- Snapshots, sound, digital zoom, and movement for cameras with a motor
- Connection details for each camera, and a log of every drop, to tell a weak network from a faulty camera

Recordings on the cameras' own SD cards cannot be opened from WatchTower yet.

## Good to know

- Passwords are encrypted for your Windows account. While a camera is connected, its login is visible to other programs running under the same account.
- Recording uses a second connection to the camera, and works only while WatchTower is open.
- Settings: `%APPDATA%\WatchTower`. Recordings: `Videos\WatchTower`, unless changed.

## For developers

Rust with egui. Video is handled by a bundled [FFmpeg](https://ffmpeg.org) (LGPL). `FFMPEG=… MEDIAMTX=… tests/run.sh` runs all tests against simulated cameras. Pushing a tag such as `v0.1.1` builds, tests and publishes a release.
