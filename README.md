<img src="docs/design/icon.png" width="128" alt="Velody, a pearly droplet on a purple background">

# Velody for Android

Velody (벨로디) is a personal voice assistant that runs on the Galaxy Z Fold8. When you (the Boss) speak, Velody answers aloud, and the entire phone screen becomes the answer.

In 1.1, the screen has no cards or fixed layouts. The language model writes a new screen for each question, and the phone renders each piece as it arrives. The current screen transforms into the next answer.

![An evening forecast turning into an outfit suggestion](docs/design/cuestream/transformation.webp)

![Velody performing its own song "우산 아래 작은 불빛"](docs/design/cuestream/song.jpg)

| Document | What's inside |
|---|---|
| [Cuestream specification](docs/cuestream.md) | The standard for streaming screens, with an overview, real-world examples, and measurements |
| [Contracts between components](docs/cuestream-contract.md) | Messages exchanged by the app, gateway, and stage server |
| [Connecting email and calendars](docs/connectors.md) | How to connect and disconnect your work Microsoft 365 and Google accounts, what your administrator approves, and what Velody reads and changes |
| [Adding a work calendar URL](docs/company-calendar.md) | How to get read-only access to just your calendar using a URL published by Outlook when you can't connect your account |
| [Conversation support](docs/conversation-support.md) | A mode that listens silently and shows helpful cards during meetings or worship services. Covers how it works with mute, what it records, the model chosen, and measurements |
| [Changelog](CHANGELOG.md) | What changed in each version |

## What Velody can do

| What you say | What Velody does |
|---|---|
| "저녁에 나가는데 뭐 입을까?" | Checks the forecast, suggests what to wear, and shows you an illustration of the outfit |
| "해파리는 왜 빛나?" | Looks up the answer, explains it in one sentence, and illustrates how it works |
| "배경화면을 지도로 띄우고 내 위치를 보여 줘" | Fills the screen with a real map centered on your current location |
| "서울역까지 안내해 줘", "가까운 주유소로 길 안내해", "걸어서 안내해 줘" | Fills the screen with a 3D nighttime map that shows buildings and follows you as you move. Velody shows the next turn and your arrival time, calls out each turn, and reroutes if you go off course. It automatically detects whether you're driving or walking. If you mount the phone with the rear camera facing the road, it shows nearby cars and people in 3D. [Say "안내 그만" or tap "End navigation" on the screen to stop navigation](docs/navigation.md) |
| "뮤를 3D로 만들어서 보여 줘" | Finds and displays a publicly available 3D model. If it can't find one, Velody finds a photo, removes the background, and builds a 3D model on the workstation. You can rotate it with your finger |
| While looking at a photo or cutout on the screen, say "이거 3D로 보여 줘" | Turns the object in the image into a 3D model. You see the cutout during the 30–70 seconds it takes to build the model. Velody won't make 3D models from photos of real people |
| "유튜브에서 한옥 짓는 영상 틀어 줘" | Finds a video that allows embedded playback and plays it in the app |
| "비 오는 날 퇴근길에 힘이 나는 노래를 만들어서 불러 줘" | Writes the lyrics and records the song, then performs it with the lyrics and background changing in time with the beat |
| "신나는 겨울 노래 틀어줘" | Picks a song, shows you the selection, and plays it if you approve |
| While a song is playing, ask "이 노래 누가 불러?" | Shows the answer on a card over the song. The music keeps playing, and the card disappears on its own once you've had time to read it |
| "오늘 내 일정 알려 줘" | Reads your work Outlook calendar aloud and shows your schedule for the day. You'll need to [connect your account once](docs/connectors.md) |
| "새 메일 왔어?" | Asks permission, then reads your Gmail and [connected](docs/connectors.md) work email and summarizes the messages aloud. Velody doesn't display them or save them in memory |
| "내일 3시에 치과 일정 넣어 줘", "그 광고 메일 지워 줘" | Creates, edits, and deletes calendar events in your work and Google accounts. Sends email and moves messages to the trash or archive, or to spam in Gmail. [Asks you to confirm each change separately](docs/connectors.md#9-making-changes) |
| When Velody hands you the mic toward the end of a song | Sing along with the lyrics on the screen. Velody only offers this when it suits the song and doesn't treat your singing as a request |
| "직원들이 신년이라 모였는데 자기소개랑 힘이 되는 말 좀 해 줘" | Greets the people in front of you and cracks a joke right away. Meanwhile, Velody looks up the company and tailors the rest of its remarks to the audience |
| "대화 지원 켜 줘" | Silently transcribes the conversation around you and [shows cards](docs/conversation-support.md) explaining unfamiliar terms and providing information you need. Velody also shows scripture readings and hymns from worship services and decisions made in meetings |
| Tap a date under "Conversation support" → "History" | Combines the day's Conversation support transcripts into a [daily summary](docs/conversation-support.md#records-and-summaries) of what happened. You can also tap an entry for that day to read the conversation word for word |
| "보관함 보여 줘", "지난주에 맡긴 일 보여 줘" | Shows the conversations and assigned tasks that Velody saved automatically and summarizes them aloud |
| Tap the Archive icon in the upper-right corner | Browse Tasks and Conversations or search by keyword. Tap a document saved by a task to read it right away. A badge on the icon shows the number of newly completed tasks |
| "어제 얘기한 거 팟캐스트로 만들어 줘" | Turns material from Archive into a podcast featuring two voices in conversation and plays it for you |
| "지난번 회의에서 가격을 얼마로 정했지?" | Searches past conversations and meeting records for passages that match your question in meaning and uses them to answer |
| "내일 아침 9시에 서버 상태 확인해 줘", "30분 뒤에 약 먹으라고 알려 줘", "평일 6시마다 퇴근하라고 해 줘" | Schedules your request. At the set time, an agent performs the task or Velody gives you a reminder. You can also schedule repeats at specific times on a given date or at regular intervals. Ask "예약해 둔 거 뭐 있어?" to see what's scheduled, then change the time or cancel by voice. These aren't phone alarms and won't wake you up |
| "지금 내가 결정해야 하는 거 있어?" | Checks work sessions and explains in plain language what you need to decide |
| "다른 폰에서 팀즈 공지 확인해 줘" | Checks the announcement by reading and tapping the screen of an Android phone connected to the computer via wireless debugging (adb). Velody can use the Velvet phone right away. For other phones, it asks permission to operate each phone the first time it uses it for that task. On any phone, it asks again only before tapping an unlabeled area or doing something hard to undo, such as sending a message, making a call, deleting something, or making a payment. The text and images on the screen are sent to the language model provider |
| "벨로디 설정에 이런 기능 추가해 줘" | Delegates the implementation, then shows you what's changing and asks for approval before merging. Tap ‘바로 적용’ in the prompt or say “벨로디, 승인” as instructed to start applying the changes. Velody asks separately whether you want to download the new version |
| "기타가 아니라 깃허브야" | Remembers what it misheard and corrects it next time |

| Gesture | Action |
|---|---|
| Microphone button at the bottom of the screen | Turns the microphone on or mutes it. When it's on, Velody keeps listening so you can carry on a conversation. The app starts muted |
| Press and hold the screen while muted | Velody listens only while you hold. Speak when the edge of the screen lights up. Velody answers when you lift your finger |
| Speaker button next to the microphone | Lets you choose when Velody speaks aloud. It cycles through Always, Headset only (Bluetooth headsets only), and Mute, in that order. Music and video audio are unaffected. The default is Always, and the app remembers your choice when you reopen it. If the headset disconnects, you may briefly hear Velody through the phone. Choose Mute when you need complete silence |
| Tap Velody's written reply | Dismisses the text that appears when you can't hear Velody. Swipe to read earlier parts of the reply. The text disappears on its own once you've had time to read it |
| Tap Velody | Stops the current reply if the microphone is muted |
| Tap a suggested question or option on the screen | Sends it as a request. It doesn't answer a pending approval prompt from Velody |
| Tap a button on a question from Velody | Answers only the question currently on the screen. While a song or video is playing, you can approve only by tapping a button, but you can still decline by voice |
| Answer by voice when a prompt says “벨로디, 승인” | Once the prompt has been visible for 1 second, saying “벨로디, 승인” is the same as tapping the first button indicated in the prompt. It doesn't mean ‘돌려보내기’ or select one of several options |
| Back | Clears the answer, leaving only Velody |
| Gear icon | Opens Settings: server address and token, Models, Connections for your work account, Keep screen on, and app updates |

When the microphone is on, say "그만하자" to end the conversation and mute the microphone again. If you started the conversation with the wake word, Velody waits for the wake word again instead.

**Approval applies only to that one prompt.** Saying “네” or just “승인” without Velody's name is no substitute for tapping the approval button. Use the button if audio from a song or video overlaps your voice, if Velody has spoken to a guest and thinks they're still with you, or if Velody's voice echoes back as it reads the approval phrase aloud. Velody can't tell speakers apart.

Other approval requests wait their turn. You usually have 180 seconds to respond after Velody finishes reading the question aloud. If you get disconnected and return to the conversation within that time, a pending prompt may reappear. Answer the new prompt. [An answer to a previous prompt or a timeout](docs/cuestream-contract.md#the-display-and-the-pending-action) doesn't count as approval.

Assigning a task to an agent is not the same as actually making a change or sending something. Some actions, such as [saving a new document in the default folder](backend/agent_system_prompt.md), don't require a separate prompt. A report that a request was passed to a tab doesn't mean the tab has started or completed the task. Approval in the app is separate from the development agent's permission to run commands.

### Talking over other apps

1. In Settings, tap **Start continuous conversation**. If Android asks for the microphone and notifications, allow them and tap again. You can keep talking while you use other apps. During the conversation your voice is sent to the Velody server.
2. To see the cursor too, tap **Open accessibility settings** and turn on **Velody cursor**. It appears only on an unlocked screen. It doesn't read or tap other apps, and it doesn't get in the way of your touches.
3. To end only the conversation, mute the microphone. The cursor stays. To turn Velody off, tap **Stop** in the notification or in Settings, or add the **Stop Velody** tile to Quick Settings. After that, Velody stays off until you tap **Turn on Velody** in the app.

Swiping the listening notification away mutes the microphone and leaves the cursor. Only **Stop** turns Velody off completely.

### Calling Velody by name (experimental)

1. In Settings, tap **Listen for ‘하이 벨로디’**. It never turns on by itself.
2. The microphone waits for the wake word even while the screen is off. The sound is checked on the phone only. It isn't saved or sent to the server.
3. Say "하이 벨로디" to start a conversation. If the phone is locked, tap the notification and unlock it yourself. Your voice doesn't unlock the phone. With the speaker button set to Always you also hear a short spoken reminder; with Headset only or Muted you see only the notification. If you don't unlock within 20 seconds, Velody waits for the wake word again.
4. When the conversation ends or the screen turns off, Velody waits for the wake word again. Muting the microphone or swiping the listening notification away also turns the wake word off.
5. If Velody misses your call, mute the microphone and tap **Teach my voice** in Settings. Say only "하이 벨로디", five times, until the count is full. Velody doesn't check the words, so it learns whatever you say. No sound is kept and nothing is sent: only a pattern of your voice stays on the phone. Tap **Delete my voice pattern** to remove it. Leaving the app or closing Settings ends the lesson and keeps the pattern you had before.

Calling does nothing while the server connection is down. While Velody waits for the wake word or learns your voice it doesn't speak first, so you won't hear scheduled reports. The wake word has been tested only with synthetic voices. In 83 voices it wasn't trained on, it recognized 25–30% of the calls, and 94–95% after it had learned the voice. After learning, 3–6% of very similar phrases such as "하이 멜로디" also started it; before, almost none did. Real voices may do worse.

Development builds have a separate test feature that reads and taps the screen. It works only on the test screens inside the app and doesn't read or operate other apps. The released app doesn't include this accessibility service.

## Architecture

```mermaid
flowchart LR
  subgraph phone[Fold8 app]
    native[Native\nMicrophone · speaker · playback]
    page[Stage web view]
  end
  native <-- WebSocket 8121 --> gw[Gateway\nvoice_gateway.py]
  page <-- WebSocket 8122 --> stage[Stage server\nstage/director.py]
  native <-- Screen events --> page
  gw <-- Requests and facts --> stage
  gw -. Only when selected .-> haru[Haru\nFull-duplex voice model]
  gw --> stt[Transcription 8130]
  gw --> tts[Spoken reports 18765]
  stage --> llm[Language model\nOpenCodeX 10100]
  gw --> llm
  stage --> paint[Images\nComfyUI 8188]
  stage --> solids[3D generation\nComfyUI 8189]
  stage --> song[Song model\nacemusic]
```

- **The phone** handles only audio and display. The workstation does all the listening, decision-making, research, drawing, and remembering.
- **The gateway** interprets speech and decides what to do. When it needs a visual response, it requests one from the stage server and uses the facts it gets back to give the same answer aloud.
- **The stage server** looks up facts and streams the screen to the phone piece by piece as the language model writes it. It also requests images, 3D models, and songs.
- GPU 0 runs the image and song models, along with the text model that writes the replies. Speech recognition runs on GPU 1. On GPU 0, recognition takes 3 times as long when the text model is busy.

## Running Velody

### 1. Workstation

```bash
deploy/install-services.sh              # Voice: install and restart the gateway, bridge, and transcriber
tools/senses/install.sh                 # Audio and memory: install two models and Bible text without starting services
tools/stage/install.sh                  # Stage: install directories, fonts, and service files without starting services
tools/solids/install.sh                 # Image to 3D: install the model (10 GB) and service files without starting services
systemctl --user enable --now velody-images velody-vectors velody-songs velody-stage velody-senses velody-solids velody-tidy.timer velody-growth.timer
python3 tools/stage/health.py           # Check which services respond
```

| Service | Address | What it does |
|---|---|---|
| `velody-gateway` | `0.0.0.0:8121` | Voice connection to the phone |
| `velody-stage` | `0.0.0.0:8122` | Generates visuals for the screen |
| `velody-bridge` | `0.0.0.0:8120` | Health checks and music files |
| `velody-stt` | `127.0.0.1:8130` | Speech transcription (faster-whisper) |
| `velody-senses` | `127.0.0.1:8131` | Identifies sounds (PE-A-Frame) and compares the meaning of texts (EmbeddingGemma 2) |
| `velody-images` | `127.0.0.1:8188` | Generates images (FLUX.2-klein-4B) and cutouts with ComfyUI |
| `velody-vectors` | `127.0.0.1:8192` | Turns images into illustrations with independently animated parts (SAM 3.1) |
| `velody-solids` | `127.0.0.1:8189` | Turns objects in images into 3D models (Pixal3D, a second ComfyUI instance) |
| `velody-songs` | `127.0.0.1:23765` | Song generation model |

Text-to-speech for reports (`tts-serve`, `127.0.0.1:18765`) and the language model connection (OpenCodeX, `127.0.0.1:10100`) are managed outside this repository. The stage also needs the `ffmpeg`, `yt-dlp`, `uv`, `omp`, `acemusic`, and `pdftoppm` (poppler-utils) commands. To follow the logs, use a command like `journalctl --user -u velody-stage -f`.

`yt-dlp` downloads songs from YouTube. If YouTube suspects this computer is a bot, it refuses the download ("Sign in to confirm you're not a bot"). On 2026-12-25, this lasted two hours after a full night of choreography training, so the songs requested that morning didn't play. Now, if YouTube rejects a request, training stops for the night. Velody sends no requests to YouTube in the two hours before training is scheduled to end at 7 a.m.

While YouTube is rejecting requests, Velody downloads songs using cookies from a signed-in YouTube session. The cookies come from two sources, and Velody tries the more recently used file first.

- **Browser on the Mac**: If YouTube still refuses the download with the cookies on hand, Velody fetches fresh YouTube cookies from the ego lite browser on the Mac and saves them to `~/.config/velody/youtube-cookies-mac.txt`. The Mac must be on, the browser must be signed in to YouTube, and `ego://flags/#allow-ego-node-cdp-cookie-reads` must be enabled. Velody contacts the Mac at most once every 5 minutes. The command for running scripts on the Mac is `ego-browser`. You can override it with `VELODY_EGO_BROWSER`.
- **Manually exported file**: Save it to `~/.config/velody/youtube-cookies.txt`. You can specify a different location with `VELODY_YOUTUBE_COOKIES`. Export the file in Netscape format as described in the [yt-dlp guide](https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp). Cookies fetched from the Mac never overwrite this file.

Velody uses this account to download songs only when YouTube rejects a request. Overnight choreography training never uses it. Since yt-dlp warns that YouTube may ban accounts used this way, it's safer to create a separate account just for downloading songs.

Optional gateway settings (service environment variables):

- `VELODY_HARU_WS`: Server address for Haru, the full-duplex voice model. If unset, the mind model writes the reply and TTS reads it aloud.
- `VELODY_RAON_URL`: The `/v1/chat/completions` URL of the local Raon server. If set, Raon writes quick replies. The mind model handles replies that require more thought and takes over if Raon fails. Off by default (#198).

### 2. Phone

Install the app and enter the server address and token in Settings. The token is in `~/.config/velody/gateway.token` on the workstation. You can also set both at once with adb.

```bash
adb shell am start -n io.github.yhzion.velody/.MainActivity \
  --es host 100.97.34.29 --es token "$(cat ~/.config/velody/gateway.token)"
```

Every device needs a token, even on the same Tailscale network. You can leave the token blank for a specific phone by listing its address on the workstation. Find the phone's address (starting with `100.`) in `tailscale status`, add it to `~/.config/velody/trusted-nets`, and restart both services.

```bash
tailscale status
echo "<phone-address>" > ~/.config/velody/trusted-nets
chmod 600 ~/.config/velody/trusted-nets
systemctl --user restart velody-gateway velody-stage
```

- List one address or network per line. A single address identifies one device. Blank lines and comments after `#` are ignored.
- If either service can't parse a line or other users can edit the file, neither service will start. See `journalctl --user -u velody-gateway` for the reason.
- In the app, use the server's IP address rather than its hostname. If you use a hostname, the stage will ask for a token.
- Replacing the phone or registering it with Tailscale again changes its address. If the token is blank, the phone will no longer be able to connect. Update the address in the file and restart both services, or enter the token in the app's Settings. Remove the old address.
- Other web pages opened on a listed phone still can't connect without a token or use images or files from the stage.
- Archive requires a token even on a listed phone. Conversations, the stage, and conversation support history work without a token, but you can only see Archive and saved documents if you've entered a token in the app's Settings.

### 3. Screen only, without a phone

Start the stage server on a different port and open it in a browser. Click the gear icon and type a question in the input field, or include the question in the URL.

```bash
CUE_PORT=8222 python3 backend/stage/director.py
# http://127.0.0.1:8222/?ask=해파리는+왜+빛나?
```

| Environment variable | Description | Default |
|---|---|---|
| `CUE_PORT` | Port | `8122` |
| `CUE_MODEL` | Model that generates visuals and song scenes. If set, it takes precedence over the model selected in the app | Unset (uses the model selected in the app) |
| `CUE_URL` | Server address used by the phone. Velody uses this address to check whether YouTube playback is allowed | This workstation's Tailscale address |
| `CUE_DATA` | Directory for fonts, assets, and recordings | `~/.local/share/velody/stage` |
| `VELODY_TRUSTED_NETS` | Comma-separated list of device addresses or networks allowed to connect without a token. If set, Velody skips the `trusted-nets` file. If set to an empty string, no devices are trusted. The gateway uses the same variable | Unset (`~/.config/velody/trusted-nets`) |

Every answer is recorded in `~/.local/share/velody/stage/recordings`. You can replay a recording to test the display without calling the model. During replay, all cues arrive at once, without the original delays.

```
http://127.0.0.1:8222/?replay=media/recordings/<filename>.jsonl
```

### 4. Voice only, without a phone

```bash
cd backend
python3 phone_sim.py --mode tap --say question.wav --listen 15   # 24kHz 16-bit mono WAV
python3 phone_sim.py --inject "오늘 날씨 어때?"                   # Simulate a spoken request from the connected phone
```

A debug build also lets you test the audio path inside the phone. A recording serves as microphone input, and the output of the phone's voice track is saved to a file (with playback muted).

```bash
P=io.github.yhzion.velody.debug
adb shell run-as $P mkdir -p files
adb shell "run-as $P sh -c 'cat > files/in.wav'" < question.wav
adb shell am start -S -n $P/io.github.yhzion.velody.LoopbackActivity \
  --es host HOST --es token TOKEN --es mic_file in.wav --es play_out out.pcm --es mode tap
adb shell "run-as $P cat files/out.pcm" > out.pcm                  # 24kHz 16-bit mono
```

`--es mode` takes either `tap` (treats the screen as being held down until the recording ends) or `continuous` (turns on the microphone).

## Code map

| Location | What it does |
|---|---|
| `app/` | Android app: audio, music playback, the stage view, and Settings |
| `backend/voice_gateway.py`, `haru_realtime.py` | Phone connection, utterance segmentation, wake and stop phrases, and conversations with Haru |
| `backend/handover.py` | Handles requests while the speaker may still have more to say: when to retract or merge requests and when to act |
| `backend/answer.py` | One response cycle: the model chooses a structure, requests information, and writes the full answer. Each sentence is spoken as soon as it's ready |
| `backend/speech.py`, `skills/korean_wit.md` | Speaking to people in the room: Haru's opening, a follow-up based on retrieved material, and a check on whether to speak. Korean humor and contemporary expressions |
| `backend/actions.py` | Information the model can request, actions it can take, and questions awaiting answers |
| `backend/booked.py` | Task schedules: how to store one-time runs and recurrences by interval, weekday, or date, calculate the next run, and describe schedules in words |
| `backend/consent.py`, `phrases.py` | Shared rules for deciding whether instructions and approvals came directly from the Boss, plus wake phrases and speech cleanup |
| `backend/protocol.py` | Messages between the phone and the gateway |
| `backend/roles.py`, `model_roles.json`, `model_choice.py` | Models and fallback order for each role, and the Boss's model selections |
| `backend/memory.py` | Conversation history, facts, a correction dictionary, and speaking style (SQLite) |
| `backend/agent_jobs.py`, `agent_system_prompt.md`, `agent_private_prompt.md` | The Boss's assistant agent: a separate run for each task and rules for carrying out tasks |
| `backend/agent_box.py`, `agent_inside.py`, `agent_tools.mjs` | The agent's sandbox (bubblewrap) and its only route out. Tasks that read email or calendars run alone, with no other tasks running at the same time |
| `backend/agent_reach.py`, `backend/agent_acts.py` | What the agent can see outside the sandbox, how it locks in the details of a proposal, and how it decides whether approval is required |
| `backend/remote_phone.py` | Steps the agent takes to view and tap the phone screen via adb. Text on the screen determines whether the agent needs to ask again |
| `backend/agent_explain.py` | Explains what commands or code in an approval request would do instead of showing them verbatim. If the agent can't explain them, it doesn't ask for approval |
| `backend/means.py` | Tools available to the agent (add new ones here) and permissions granted by the Boss |
| `backend/private_read.py`, `google_read.py` | What email and calendar reading tasks can request. Sends equivalent queries to Google and work accounts and identifies the account each result came from |
| `backend/calendars.py`, `backend/mails.py` | Calendar and email changes for both accounts. Executes only approved proposals and refers only to items already read |
| `backend/company.py`, `microsoft.py`, `company_read.py` | Two ways to read work email and calendars: direct sign-in (Graph) or Microsoft 365 connected to the Boss's Claude account. Reads use the second option only if the first is unavailable. All changes and all Google account operations go through the connector runner in `company_read.py` |
| `backend/connectors.py` | The list of connections shown under Connections in the app's Settings (add new ones here) and their status |
| `backend/company_calendar.py` | Reads out the work calendar one day at a time using only event titles, locations, and times. If no account is connected, reads the calendar published by Outlook (ICS) |
| `backend/rex_observer.py`, `context_monitor.py`, `dev_loop.py` | Work session monitoring and the voice-driven development loop |
| `backend/dev_review.py` | Two on-premises model reviewers look for defects in changes before the Boss is asked for approval. They don't sign off on changes, and their findings stay on this computer |
| `backend/coordinator.py` | The coordinator decides whether to add a request to a task in progress or start a new task, and gathers tasks awaiting a decision |
| `backend/pr_refresh.py` | Merges main into open PRs without calling a model if only version numbers and the changelog conflict. Leaves code conflicts untouched |
| `backend/stage/director.py`, `streams.py`, `prompts.py`, `cues.py` | The stream that generates the display, prompts, cue parsing, and the server |
| `backend/stage/lookup.py`, `finder.py` | Searches for facts, photos, videos, and 3D assets |
| `backend/stage/maps.py` | Real-world maps with locations marked |
| `backend/navigation.py`, `backend/stage/web/nav.js`, `backend/stage/basemap.py` | Navigation: routing, turn-by-turn directions, the 3D map view, and map tile retrieval |
| `tools/eyes/`, `backend/stage/eyes.py`, `backend/stage/web/reality.js` | Navigation camera: detects cars, people, traffic lights, and lane markings and renders them in 3D |
| `backend/stage/charts.py` | Plots charts using only retrieved figures. Filters out charts the model made up |
| `backend/stage/painter.py`, `vectors.py` | Generates images and vector illustrations |
| `backend/stage/solids.py` | Turns objects in photos or cutouts into 3D models |
| `backend/stage/songs.py`, `performance.py`, `analyze.py`, `align.py` | Songwriting, recording, beat analysis, and performance |
| `backend/stage/taste.py`, `palate.py` | Identifies genre, mood, danceability, and vocals from a song's audio |
| `backend/stage/foresight.py` | Prepares in advance of a question |
| `backend/stage/web/` | The stage running on the phone: cue playback (`stage.js`), Velody (`velody.js`), and 3D (`solids.js`) |
| `tools/stage/` | Tools for installation, health checks, and display inspection |

## Models and memory

- In Settings, open "Models" to choose a model for each of 15 roles: conversation and decision-making, quick decisions, visual generation, teacher-style explanations, speaking to people in the room, image and video analysis, conversation support, conversation support cards, conversation summaries, song scenes, choreography, lyrics translation, delegated tasks, app fixes, and app review. The default is Bunker Flash. The exceptions are Claude Opus 5.6 for teacher-style explanations and speaking to people in the room, Glimmer running on this computer for conversation support, conversation summaries, and app review, and Claude Sonnet 5.6 for conversation support cards. Velody tries the selected model once in that role and switches only if it succeeds. For song scenes, the change takes effect with the next song you play. `ROLES` in `backend/model_choice.py` defines the role names, default models, and requirements. The app displays the list exactly as the server sends it.
- If the selected model fails, Velody switches to a fallback. The fallbacks for conversation are listed in `backend/model_roles.json`, and those for other roles are in `ROLES`. Teacher-style explanations and app fixes use only the selected model. If that model doesn't respond to a request for a teacher-style explanation, Velody says it can't prepare one right now.
- Conversations and memories are stored in `~/.local/share/velody/memory.db` on the workstation. If you correct something Velody misheard, the correction applies starting with the next transcription.

## Building and testing

```bash
./gradlew :app:testDebugUnitTest :app:assembleDebug
python3 backend/tests/run.py
```

The debug build installs as `io.github.yhzion.velody.debug`, so you can use it alongside the release build.

The version follows [Semantic Versioning 2.0.0](https://semver.org/) and is stored in `VELODY_VERSION_NAME` in `gradle.properties`. Release tags use the format `vMAJOR.MINOR.PATCH`. CI checks that the tag matches the version.

## Production releases (CI)

Releases are built on a self-hosted GitHub Actions runner.

1. Coordinate the release with other open changes. Increment `VELODY_VERSION_NAME` and `VELODY_VERSION_CODE` in `gradle.properties` and align `SERVER_VERSION` in `backend/protocol.py`.
2. Write each change in English in `CHANGELOG.md`. Add its Korean in-app text to `guards/updates.ko.json` and link fixes to their [incident evidence](guards/README.md#something-was-repaired).
3. After the final version check, CI, and approval, tag the exact merged commit. The example below requires separate publication authorization.

```bash
git tag -a v1.0.0 "$MERGED_SHA" -m "Velody v1.0.0"
git push origin v1.0.0
```

- `.github/workflows/ci.yml`: Runs backend and Android unit tests and builds the debug APK on every PR and every push to `main`.
- `.github/workflows/release.yml`: Validates the tag, runs unit tests, builds a signed APK, verifies its signature, generates `velody-update.json`, and uploads the release to GitHub Releases.

The app checks `velody-update.json` for a new version, verifies the SHA-256 checksum, and opens the installer. When the voice-driven development loop finishes a release, Velody asks "새 버전을 지금 받을까요?" Even if you tap ‘지금 업데이트’ or follow the prompt to approve by voice, you still have to tap the Android installation confirmation yourself.

Required repository secrets:

| Name | Value |
|---|---|
| `VELODY_KEYSTORE_BASE64` | Base64-encoded release `.jks` file |
| `VELODY_KEYSTORE_PASSWORD` | Keystore password |
| `VELODY_KEY_ALIAS` | Key alias (e.g., `velody`) |
| `VELODY_KEY_PASSWORD` | Key password |

Never commit the keystore or passwords to the repository.

## Self-hosted runner

The runner on this workstation is labeled `velody`. Workflows run on `[self-hosted, linux, x64, velody]`.

```bash
gh api repos/yhzion/velody-android/actions/runners --jq '.runners[] | "\(.name) \(.status)"'
systemctl --user status actions-runner-velody.service
```

## Known limitations

**Wait times**

- From the moment you finish speaking, it takes about 0.7 seconds for processing to start, 1.2 seconds for the model to decide what to do, and 2.4 seconds for you to hear the first words. These are medians assuming 0.2 seconds for speech recognition. Velody waits to see if you have more to say before acting on an instruction, so even in the best case it takes about 1.7 seconds to act. If the model takes longer to think, you may wait more than 5 seconds for the first words.
- If you pause for more than 1.4 seconds, Velody may process what you say before and after the pause separately. Saying "어" or "음" or coughing during a pause restarts the wait. Without any other speech, this can happen at most twice.
- Once the material is ready, the answer usually starts to appear after about 3 seconds, and the display is complete after about 26 seconds. These are the medians across 8 recorded answers.
- Looking up the material comes first. Most lookups took 1–9 seconds, but an exchange rate question that required a live web search took 22 seconds.
- For a new song, it took 51 seconds from the request to the first line. This was a single measurement.

**Visual quality**

- Velody generates the display from scratch each time, so even the same question looks different each time. Text can occasionally blend into the background, or the layout may look awkward.
- The model is instructed to use only the material it retrieves, but it can still make mistakes. For important figures, check the sources shown alongside them.
- Illustrations are imaginary. Velody uses only photos, videos, and 3D assets to show what things actually look like.
- When a 3D model is made from a single photo, AI estimates what the unseen back looks like. The on-screen source line notes this.
- A smaller model may be faster or cheaper, but the visuals may be less polished.

**Requirements**

- The workstation must be on and connected to the phone. The phone alone can't hold a conversation or generate visuals.
- Velody was designed for one Boss and one workstation with two 96 GB GPUs. It hasn't been tested on less powerful hardware.
- Your questions and the information Velody retrieves go to the provider of your chosen language model. If you've connected a work account, this includes calendar event titles, locations, and times, as well as emails you ask Velody to read. Data also passes through Anthropic when you use Claude to read from or make changes to your work account, or when you use your Google account. Speech recognition and voice conversations run locally on the workstation.
- The server connection uses unencrypted HTTP. Use it only on a private network such as Tailscale, and don't expose the ports to the internet.

**Voice**

- Leaving the microphone on drains the battery continuously. Muting turns the microphone off. The phone's microphone indicator may stay on while Velody replies, but no audio leaves the phone during that time.
- If you leave the app while muted, Android may suspend it. When you return, you'll hear reports on tasks that finished while you were away. Reports more than 30 minutes old may not play.
- Velody doesn't distinguish between speakers. While the microphone is on, it may treat speech from people nearby as a request.
- Haru supports up to two simultaneous sessions. Any additional sessions receive spoken reports only, with no conversation.
- When the phone isn't using playback as a reference for echo cancellation, Velody treats any utterance that ends within 1 second after it finishes speaking as an echo of its own voice and discards it. It misses interruptions during that window. If Velody starts replying almost immediately after the Boss's last utterance (within 0.2 seconds), the final audio frame of that utterance may not be recognized as coming after playback stopped, so the utterance may be discarded. This rule doesn't apply when the playback reference is in use.
- The phone stays in voice call mode while a conversation is open. On speakerphone, you can't start a voice keyboard such as Typeless that refuses to record in that mode.
- To finish updating the app, you must tap the confirmation button on Android's installation screen yourself.
