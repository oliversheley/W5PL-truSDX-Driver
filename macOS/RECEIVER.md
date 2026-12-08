# Native macOS receiver (development prototype)

This is an AppKit application built from Swift, not a replacement audio driver. It starts the existing Python driver with receive-only mode and TCP CAT on localhost:4542, exposes start/stop controls and a bounded diagnostic log, and avoids forcible process termination. The app does not send TX commands. The driver still requires Python, pyserial, PortAudio and BlackHole 2ch. Receive-only is not a hardware PTT interlock.

Build locally after installing Xcode Command Line Tools and following the driver installation instructions:

    xcode-select --install
    ./macOS/install.sh
    ./macOS/build-receiver.sh
    open "macOS/build/truSDX Receiver.app"

On an Apple Silicon Mac the local compiler defaults to arm64. This bundle is for local development; it is not a signed/notarized distributed installer. If moved, choose the original driver repository in the app. Stop existing driver instances first. WSJT-X uses 127.0.0.1:4542 for CAT, USB mode and BlackHole 2ch for audio; keep TX disabled in WSJT-X.

## Direct CoreAudio integration

A native UI alone does not create an audio endpoint that WSJT-X can select. The next design stage is a separate virtual CoreAudio device using AudioServerPlugIn (Apple recommends this for virtual devices rather than AudioDriverKit), with a bounded PCM IPC bridge, explicit RX and TX direction, sample-rate conversion, timestamps, device lifecycle and fail-closed PTT control. It must be tested with real macOS audio clients and device installation/signing requirements. Replacing BlackHole without those components would remove the audio connection to WSJT-X. No virtual device, audio driver installation, or notarization is implemented here.

References: [Apple virtual audio device sample](https://developer.apple.com/documentation/coreaudio/creating-an-audio-server-driver-plug-in), [Apple AudioDriverKit guidance](https://developer.apple.com/documentation/audiodriverkit/creating-an-audio-device-driver).

CI built the app on arm64 macOS in [run 47969730849](https://github.com/oliversheley/W5PL-truSDX-Driver/actions/runs/47969730849). A successful compile does not demonstrate GUI behavior or real radio reception.
