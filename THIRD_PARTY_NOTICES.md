# Third-party notices

This project includes or depends on the following third-party software:

- TensorFlow Lite 2.14.0 and the `tensorflow-lite-api` classes — Apache License 2.0.
  The `app/libs/tensorflow-lite-api.jar` file is the API classes JAR extracted from
  `org.tensorflow:tensorflow-lite-api:2.14.0` to avoid a duplicate Android manifest
  namespace while keeping the TensorFlow Lite implementation.
- MediaPipe `face_landmark.tflite` — Apache License 2.0.
  Source: MediaPipe face landmarker assets.
- AndroidX CameraX 1.6.2 — Apache License 2.0.
- AndroidX Compose, Activity, Core — Apache License 2.0.
- Kotlin Standard Library — Apache License 2.0.

Server-side Python dependencies (not bundled in the APK):

- faster-whisper — MIT License.
- SpeechBrain — Apache License 2.0.
- OpenCV — Apache License 2.0.
- PyTorch — BSD-3-Clause License.

These packages remain under their respective licenses. No endorsement by the
copyright holders is implied.
