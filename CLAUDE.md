# Halo

A meeting-assistant overlay for macOS, written in Rust (eframe/egui).

- Build the Mac app: `./make-app.sh` installs it as `/Applications/Halo.app`,
  the only copy on the Mac (`--no-install` leaves the build at
  `target/bundle.noindex/Halo.app` instead; ".noindex" keeps it out of Spotlight). Release build, icon
  from `assets/Halo.icns`, signed ad-hoc with a name-based identity so macOS
  permissions survive rebuilds.
- Log of sessions (listening, lines heard, notes saved): `~/Library/Application
  Support/Halo/halo.log`. A session's transcript is kept in
  `session-draft.md` there and recovered into notes if Halo didn't quit cleanly.
- Test quiet speech: `halo-assistant --check-file <16-bit mono wav> [rms] [noise]`.
- Teleprompter (`prompter.rs`: script matching, reading speed; UI in
  `main.rs`): `halo-assistant --check-prompter <script.txt> <wav>` plays a
  reading in real time and prints where it follows. Preview screenshots:
  `HALO_VIEW=prompter` / `prompter-edit` / `prompter-notes` with `--screenshot`. Unit tests:
  `cargo test`.
- Quick build: `cargo build`. Running the bare `target/*/halo-assistant`
  refreshes `target/bundle.noindex/Halo.app` and reopens itself through it (macOS only grants
  Microphone / Screen Recording to a real app bundle).
- Audio self-test: `open -n /Applications/Halo.app --args --check-audio 15`
  (opening it through the app, so macOS applies
  Halo's own permissions).
- Auto contrast (`contrast.rs`): samples the screen behind the panel about
  once a second (ScreenCaptureKit, Halo excluded) and raises the panel's
  opacity above the See-through setting until text keeps 4.5:1 contrast.
  `halo-assistant --check-contrast x y w h` (run through the app bundle for
  Screen Recording permission) prints what a screen area needs.
- Pushing the window up into the menu bar tucks it into a small tab above
  the menu bar (`dock`/`undock` in `main.rs`, window level in `platform.rs`);
  click it, drag it, or Cmd \ brings it back.
- While listening, a blue glow hangs from the menu bar and moves with the
  sound (`glow_step` / `paint_glow` in `main.rs`, its own click-through
  window styled by `platform::style_overlay`; Settings can turn it off).
- "Center" in the teleprompter (or Settings) pins the window at the top
  middle of the screen, under the camera (`keep_centered` in `main.rs`);
  dragging Halo lets go of it.
- Assistant powers (Settings > AI, Claude Code only): "Use my connected
  accounts" drops `--strict-mcp-config` so the person's claude.ai connectors
  load, and "Control my Mac" adds file reading plus Halo's own screen tools
  (`computer.rs`, an MCP server run as `halo-assistant --computer-mcp`;
  needs Accessibility). Both run with `bypassPermissions`; steps stream
  into the chat with a Stop button. `halo-assistant --check-ask "question"`
  asks once with both on and prints each step.
- Voice commands (`voice.rs`, setting in Settings > AI): a line from the
  person's own mic that starts a sentence with "Halo" (or "hey/ok hello",
  how whisper writes "Hey Halo" in some accents; never bare "hello")
  becomes a question (`on_voice_line` in `main.rs`); "Halo" alone waits
  12 s for the request; the mic button in the question box (or
  Cmd+Shift+Space) waits 25 s with no wake word (`arm_voice`),
  "Halo, stop" cancels running answers.
- Telling voices apart (`speakers.rs`, Settings > "Tell voices apart"):
  each phrase gets a voice print from two models (CAM++ and WeSpeaker
  ResNet34 via sherpa-onnx, linked statically; downloaded once into
  `models/`). Other people become `Speaker::Person(n)` ("Speaker n", click
  the name in the transcript to rename); your own voice is learned from
  the mic into `my-voice.json`, so someone else at your mic gets their own
  label and can't give voice commands, and the call heard through your
  speakers is dropped as echo. `halo-assistant --check-speakers call|mic
  <wav>` prints who said each line (set `HALO_VOICE_FILE` to a scratch
  file to keep the real voice print out of it; `HALO_VOICE_DEBUG=1` prints
  likeness scores). `HALO_PREVIEW=1 HALO_VIEW=transcript` previews it.
- Screenshot without a window in front: `halo-assistant --screenshot out.png`.
- Only one Halo runs at a time (lock in `~/Library/Application Support/Halo`).

Code map (`src/`): `main.rs` UI and session logic, `audio.rs` microphone and
call-sound capture, `speech.rs` on-device Whisper transcription (cutting sound into phrases and
"who's talking" on one thread, transcribing on another, so the teleprompter
keeps moving while a phrase is transcribed), `calls.rs`
meeting detection (another app using the mic), `ai.rs` answers via Claude
Code (`claude -p`) or an API key, `store.rs` settings, notes and the teleprompter script,
`speakers.rs` telling voices apart, `platform.rs` window hiding and global shortcuts, `bundle.rs` app bundle,
permissions and single instance.

`tools/` contains a local cmake used to build whisper.
