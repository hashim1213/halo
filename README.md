# Halo

A meeting assistant that floats over your Mac. Halo listens to your calls, writes
a live transcript on your own computer, tells the people talking apart, and
answers questions about the meeting with Claude, using your own Claude
subscription. When the meeting ends it saves notes with a summary, decisions and
action items. It also has a teleprompter that follows you as you read.

> **Personal use only.** Halo is free for you to use on your own Mac. It may not
> be sold, used in a business, or offered as a service. See [LICENSE](LICENSE).

![Halo during a call](docs/screenshots/live-call.png)

## What it does

**Live help on calls.** Halo starts by itself when Zoom, Teams, Meet, FaceTime or
any other app uses your microphone. Press **Assist**, or ask "What should I say?",
"Follow-up questions" or "Recap so far", and Claude answers from what was just
said (and, if you like, a screenshot of your screen).

**A transcript that knows who's talking.** Speech is turned into text on your Mac
with Whisper; nothing is sent anywhere to transcribe it. Halo learns your voice
and labels everyone else Speaker 1, Speaker 2... Click a name to rename it.
Someone else talking into your mic gets their own label too.

![Transcript with speakers told apart](docs/screenshots/transcript.png)

**Notes when the meeting ends.** A title, summary, decisions, action items and the
full transcript, saved as Markdown in `~/Documents/Halo Meetings` and listed
under History.

**A teleprompter that follows you.** Paste a script and start reading: Halo
scrolls at your pace, waits when you pause, finds you again if you skip ahead,
and notes which parts you missed. **Center** pins it at the top of the screen,
under the camera, so you keep eye contact. Jot your own notes below the script.

![Teleprompter](docs/screenshots/teleprompter.png)
![Teleprompter with notes](docs/screenshots/teleprompter-notes.png)

**Voice commands.** Say "Hey Halo, what's my next meeting?", or press
Cmd Shift Space and just say it. Only your own voice counts.

**Optional powers (off by default).** Let Claude use the accounts you've
connected at claude.ai (calendar, email, Drive and more) and act in them, or let
it see your screen, click, type and open apps. Every step it takes shows in the
chat with a Stop button.

**Stays out of the way.** Undetectable mode hides Halo from screen sharing and
recordings. See-through panel with auto contrast. Push it up into the menu bar to
tuck it away. A soft blue glow under the menu bar shows when it's listening.

![Settings](docs/screenshots/settings.png)

## Requirements

- A Mac with Apple silicon (M1 or newer), macOS 14 Sonoma or newer
- About 800 MB of free space for the on-device speech and voice models
  (downloaded the first time)
- For AI answers: a Claude Pro or Max subscription (or an Anthropic API key)

## Install

1. Download `Halo-0.1.0-macOS-AppleSilicon.zip` from the
   [latest release](../../releases/latest) and unzip it.
2. Drag **Halo.app** into your **Applications** folder.
3. Halo isn't notarized by Apple, so the first time, **right-click Halo.app >
   Open**, then **Open** again. (If macOS says it's damaged or won't offer
   Open, run this once in Terminal: `xattr -dr com.apple.quarantine /Applications/Halo.app`.)
4. Allow what macOS asks for:
   - **Microphone**: to hear you.
   - **Screen & System Audio Recording**: to hear the other people on the call
     (and, if you turn it on, to look at your screen). Turn Halo on in System
     Settings > Privacy & Security > Screen & System Audio Recording, then
     reopen Halo.
   - **Accessibility** (only if you turn on "Control my Mac").

The first time it listens, Halo downloads its speech engine (Whisper) and voice
models, once.

## Use your Claude subscription

Halo answers through **Claude Code**, Anthropic's command-line tool, signed in
with your own Claude account. Your Pro or Max plan covers it; there's no API key
and no separate bill.

1. **Install Claude Code.** Open Terminal and run:

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash
   ```

   (Or, if you use Node: `npm install -g @anthropic-ai/claude-code`.)

2. **Sign in with your Claude account.** In Terminal, run `claude`. The first
   time, it asks how to log in: choose your **Claude account (Pro/Max
   subscription)** and finish in the browser window it opens. Type `/exit` when
   it's done. (Already installed? Run `claude` and type `/login`.)

3. **Check it works:** `claude -p "say hi"` should print an answer.

4. **In Halo, open Settings (Cmd ,) > AI** and make sure **"Answer with Claude
   Code (uses your Claude subscription)"** is on. It is by default. Halo finds
   Claude Code in the usual places (`~/.local/bin`, Homebrew, npm). If Settings
   says "Claude Code isn't installed here", quit and reopen Halo after step 1.

That's it: press **Assist** on your next call.

**Optional, in the same Settings section:**

- **Use my connected accounts.** Lets Claude use the connectors you've added at
  [claude.ai](https://claude.ai) (Settings > Connectors), such as Google
  Calendar, Gmail or Drive, and act in them ("move my 3 pm to tomorrow").
- **Control my Mac.** Lets Claude take screenshots, click, type, open apps and
  read your files. macOS asks you to turn Halo on under Privacy & Security >
  Accessibility.
- **Voice commands.** "Hey Halo, ..." while Halo is listening.

Both powers run without asking before each step, so turn them on only if you're
comfortable with that. Halo never takes instructions from what other people say
on a call or from the emails and pages it reads.

**No subscription?** Paste an Anthropic API key in Settings > AI instead (billed
by Anthropic per use; kept in your Mac's Keychain). Without either, you still get
the live transcript, the teleprompter and basic notes.

## Shortcuts

| Keys | What it does |
|---|---|
| Cmd \\ | Show or hide Halo |
| Cmd Enter | Ask about the meeting (Assist) |
| Cmd Shift \\ | Start or stop a session |
| Cmd Shift Space | Say a request out loud |
| Cmd R | New chat |
| Cmd , | Settings |
| Cmd Arrow keys | Move the window |
| Cmd Shift Up / Down | Scroll the answer (or the teleprompter) |

## Privacy

- Listening and transcription happen on your Mac. Audio is never uploaded.
- Your voice print and settings stay in `~/Library/Application Support/Halo`.
- When you ask Claude something, the transcript so far (and a screenshot, if
  "Use my screen" is on) is sent to Anthropic through your own Claude account.
- Meeting notes are plain Markdown files in `~/Documents/Halo Meetings`.

Halo records conversations. Make sure the people you talk to are OK with that,
and follow the recording laws where you live.

## Build it yourself

You need the Xcode Command Line Tools (`xcode-select --install`),
[Rust](https://rustup.rs) and CMake (`brew install cmake`). Then:

```sh
./make-app.sh          # builds and installs /Applications/Halo.app
cargo test             # unit tests
```

`CLAUDE.md` describes how the code is laid out and the test commands.

## License

Personal, non-commercial use only. See [LICENSE](LICENSE). Halo uses open-source
components under their own licenses, including
[whisper.cpp](https://github.com/ggerganov/whisper.cpp) and
[sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx); the speech and voice
models are downloaded from their publishers.
