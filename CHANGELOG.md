# Changelog

This file follows the [Keep a Changelog](https://keepachangelog.com/) format, and version numbers follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.2.86] - 2027-01-03

### Changed

- One internal server test no longer fails by chance when tests run side by side. Nothing changes in how Velody works.

## [1.2.85] - 2027-01-02

### Added

- Velody can prepare phone actions without screen sharing. These new actions stay off until the phone can verify who is speaking and that the voice is live.

## [1.2.84] - 2027-01-02

### Changed

- CI uses a dedicated release runner and reuses successful checks only for identical code, scope and tool environment. Missing or stale evidence still runs the full checks.

## [1.2.83] - 2027-01-02

### Fixed

- Stopping a server rollout by hand no longer makes Velody ask you later to repair a failure that did not happen.
- Velody no longer asks whether to repair a failed server rollout after a later one has applied that version.

## [1.2.82] - 2027-01-02

### Added

- Ask about the next alarm Android knows about, battery level, charging or free storage without leaving Velody or sharing your screen. The answer appears briefly over what you were doing. You can opt into reading spoken answers aloud if your PC supports private speech.

## [1.2.81] - 2027-01-01

### Added

- With Veloride 0.11.0 or later on this phone, you can approve a request in Velody and allow screen sharing without copying an invitation. The answer comes back to Velody. If your PC supports private speech, you can also hear the answer without adding it to your conversation history.

## [1.2.80] - 2027-01-01

### Added

- When explaining a mechanism, Velody can build a labelled 3D diagram and focus on the parts as she names them.
- Drag a 3D object to turn it, pinch to zoom in or out, and double-tap to reset the view. The view stays where you leave it.

### Fixed

- A 3D model that arrives after the answer now replaces the photo on the same screen without a second request.

## [1.2.79] - 2027-01-01

### Changed

- When the usual model is away, the on-premise stand-in now answers sooner because it no longer thinks before a quick reply.

### Fixed

- Conversation summaries, especially of long conversations, no longer fail because the on-premise model spent its whole answer on thinking, and they are ready sooner.

## [1.2.78] - 2027-01-01

### Added

- When the shape of a thing is the answer, it now stands in 3D without being asked for.
- A 3D thing with labelled parts now turns to one part after another and marks it while Velody speaks.
- A main object of a 3D music video that neither the object store nor the model library has is now also made into 3D from a photo, and takes the place of its simple drawn shape when it is ready.

## [1.2.77] - 2027-01-01

### Added

- A rough 3D model can now appear first, within seconds, while the finer one is still being made from a picture, and the finer one then takes its place. This works only on a server where the research-only FLiTo model was installed with `tools/flito/install.sh`.

## [1.2.76] - 2027-01-01

### Changed

- Objects in 3D music videos that are replaced with NVIDIA SimReady models now show their real colors and surfaces instead of looking like white metal. Large models such as vending machines, lockers and school desks now appear too, and repeated objects no longer run out of room. The server must also be updated.

## [1.2.75] - 2027-01-01

### Changed

- While a song plays, the player and other controls now fade after 8 seconds without a touch, and a touch or a key press brings them back. The touch that brings them back doesn't pause, skip, or stop the song. This works once the server also runs the same version.

## [1.2.74] - 2027-01-01

### Fixed

- While Velody plays a song, the media buttons of your car, headset and phone now control it, and they show the title, artist and, when there is one, the cover (your phone fetches it from the picture's own site, usually YouTube). Before, they could go to another music app.

## [1.2.73] - 2026-12-31

### Changed

- When the model you chose for a role fails, GLM is now the first to take over, before any Claude model. GLM takes two requests at once, so the rest of a screen goes on to Claude without waiting. The models on this workstation still come last. Conversation support, conversation summaries, and app review stay on this workstation as before. The server must also run 1.2.73.

## [1.2.72] - 2026-12-31

### Added

- Reality View now shows your surroundings as the camera sees them. The street, buildings, signs, and vehicles stand around you in 3D with their own shapes and colors, and the roadside you pass stays beside you. Parts that the camera can't see are left empty. Tap “Map” to return to the overhead map.
- These surroundings need the new `velody-reality` service. On the workstation, run `tools/reality/install.sh`, then `systemctl --user enable --now velody-reality`. Without it, you see the simple figures as before. While these surroundings show, the phone receives about 240 KB per second, or about 0.85 GB an hour.

### Removed

- Navigation no longer shows the small camera picture in the upper right corner. The camera is still used to build the view around you.

### Fixed

- The weather behind the screen now shows snow when the Korea Meteorological Administration reports it. It used to draw rain.
- Velody now takes the sky of this moment from what the Korea Meteorological Administration observes. It used to take a forecast for one or two hours later, so what she said and drew could miss falling snow.

## [1.2.71] - 2026-12-31

### Changed

- Role fallbacks now try GLM before DMVM flash and DMVM nano, including lessons that prefer Claude Sonnet 5.6. DMVM flash is Mistral 5 Nano and DMVM nano is Muse Glimmer 1.5.
- The fixes below work once the server also runs 1.2.71.

### Fixed

- When the model you chose for lessons fails, Velody now really goes on to the next one. Before, only the chosen model was asked and you heard that no lesson could be prepared.
- Picking pictures now also goes on to the next model when the chosen one fails. Before, the same model was asked twice.
- Sorting the surface patterns of 3D scenes and judging recorded dances reach the models on this workstation again. Their servers had moved to other ports.

## [1.2.70] - 2026-12-31

### Changed

- The three fixes below work once the server also runs 1.2.70.

### Fixed

- When an Android task stops at a button that is left to you, Velody now says so in the conversation too. Before, only the task window said it, and the conversation said that the task could not be carried out.
- Velody again starts on requests that have nothing to do with your phone's apps, such as the weather, as soon as she hears them. Since 1.2.65 she first waited up to 0.8 seconds in case you went on speaking. She still waits while an Android task is open.
- Reality View now shows motorcycles. Before, the camera's detector used another name for them and they were left out.

## [1.2.69] - 2026-12-31

### Changed

- If an Android task stops at a button that Veloride leaves to you, such as a confirmation, Velody now tells you to check the screen and press it yourself.

### Fixed

- When you leave Velody while Veloride works on a task you started, Velody now stays connected until the result arrives. Before, Android could pause the app and the result was lost.
- The result of an Android task now stays on the screen until you close it, even if the connection to the server is lost and restored.

## [1.2.68] - 2026-12-31

### Removed

- Velody no longer uses the separate Haru conversation server. Conversation continues through the usual gateway, and the phone no longer reports a Haru connection in its health check.

## [1.2.67] - 2026-12-30

### Changed

- When the server's NVIDIA SimReady library is on, 3D music videos use matching models for props and scenery. The original shapes stay in place while models load or if they're unavailable. Tap Credits to see the sources.

## [1.2.66] - 2026-12-30

### Changed

- To prepare a new group dance for review, Velody now needs a continuous record of each dancer's movements while they're on stage. When dancers crowd together, Velody can raise the camera slightly in wide shots to show more of the group.

## [1.2.65] - 2026-12-30

### Added

- Ask Veloride to work in an Android app on this phone or another phone you approve. You can review the request, clarify it, stop it and see the result in the same conversation. If the selected phone cannot finish, Velody does not retry through another phone or a service connector.

## [1.2.64] - 2026-12-30

### Added

- When the NVIDIA SimReady library is enabled on the server, you can find any of its 2,428 3D models by its exact model ID. You can also find 632 representative models by their Korean or English names. Tap Credits to see the model's creator, source and license.

## [1.2.63] - 2026-12-30

### Fixed

- Short messages from the server, such as the state of the conversation and small changes of the screen, reach the phone at once again. Since 1.2.62 some came up to 0.04 seconds later.

## [1.2.62] - 2026-12-30

### Added

- Work that the queue has already started keeps running while the server changes to a new version. If the new version doesn't start properly, the server goes back to the version you were using. You can also go back to the previous version yourself.
- You can stop a podcast while it is being made by saying "그만해". If the queue can't be reached at that moment, Velody remembers it and stops the podcast once it's connected again.

### Changed

- The server programs that run the conversation and the screen have been rebuilt. What you say and what you see stay the same. If a new one doesn't start, the server goes back to the version you were using.
- Podcasts are now made in the queue. You can see on the screen that one is being made, and it carries on after a restart or an interruption without writing the script or recording finished lines again. If the queue can't be reached, Velody says it will make the podcast once it's connected.
- If a podcast has been finished for more than 30 minutes by the time Velody can tell you, it only says the podcast is ready and doesn't start it by itself.

## [1.2.61] - 2026-12-29

### Fixed

- A job of the agent can now only take files from its own working area into a proposal.
- A job of the agent connects to phones only inside your own networks, and asks you before it uses one that only calls itself a phone you have already allowed.
- Velody keeps more files with passwords or keys away from jobs, such as password tables in documents, locked files, mail attachments and archives it cannot open.
- Files named like passwords are recognised however their names are stored, for example when they come from a Mac.
- Every file of yours that a job replaces is now kept, also when it is replaced more than once, and a change that fails leaves no unfinished file behind.
- Velody no longer says something was not done when part of it was done, or when it may have gone through.
- Before Velody types into what may be a password field, the question now shows you the words.
- Words meant for a tab are typed only where an agent such as omp is running, not into a command shell or another program, and nothing is sent or closed when the program in the tab has changed since you agreed.
- A mail, Telegram message or file for your Mac that got no answer is reported as possibly sent, and a mail with a refused address as only partly sent.
- A job can no longer move or throw away a folder that holds Velody's own program.
- Changes that jobs make to your files at the same moment are done one after the other, so that none is lost.
- A job's look at your work history no longer goes into hidden or secret folders, or through links.
- If Velody can't tell what of yours a job has read, it does not use the web for that job.
- A job that goes on with an interrupted one counts what already lies in its box as read, so you are asked before it uses the web.
- A search can no longer go out while a phone screen is being read and is not yet counted as read.
- A request of a job that fails no longer writes its words into the system log.
- A job's box can no longer open connections to the machines beside this one.
- Looking at what was done in your projects can no longer run a program that a folder you received names.
- A job's look at your work history stays out of hidden and secret folders, however a folder leads there.
- When a job is told names of files it could not take, that counts as read, so you are asked before it uses the web.
- A mail or message proposed while a file is still coming in now says that the job has read it.
- An answer of a job that is far too long is cut short, so that it cannot use up the computer's memory.
- What a stopped job had brought from your Mac or a phone counts as read for the job that goes on.
- A failed request of a job that reads your mail or calendar leaves none of its words in the system log.
- A file from your Mac is not kept on this computer before it has been checked, also when the job is stopped midway.
- A broken request from a job can no longer use up the computer's memory.
- A file with unusual content can no longer stall a job while it is checked for passwords.

## [1.2.60] - 2026-12-29

### Changed

- When the first check rejects a product photo or takes too long, Velody can now ask Clef to check public thumbnails for watermarks. She sends neither your search terms nor your conversation to Clef.

## [1.2.59] - 2026-12-29

### Fixed

- When talk in the room cuts short an order that Velody reads for your approval, that same talk no longer breaks off her second reading too, so your spoken yes counts once she has read it.

## [1.2.58] - 2026-12-28

### Fixed

- Hands and forearms are less likely to disappear into Velody’s head when she plays an already learned dance or a dance she learns later.

## [1.2.57] - 2026-12-28

### Changed

- The screen cast now also says which way the phone is turned, which of its screens is in use and where the camera is. A presentation page that reads this can show a phone that folds and turns along with yours.

### Fixed

- Casting no longer stops and starts again when you fold, unfold or turn the phone. Viewers keep the last picture for a moment, and then it goes on.
- If the picture or sound of a cast is held back for a moment, viewers get a fresh start right after it. Before, their picture could stay broken.

## [1.2.56] - 2026-12-28

### Changed

- Menus, most settings and the clock now appear in English. Route signs, your connections and model names follow once your Velody server is updated too. You can still speak and type in Korean, and Velody answers in Korean.
- The fixes below take effect once your Velody server is updated too.

### Fixed

- If the connection to GitHub drops while a change you approved is being applied, Velody no longer has the finished change built again or forgets to publish it. If it can't tell whether the change was applied, it asks you whether to try again or cancel.
- If you ask for more changes while Velody is asking whether to send a change back, "돌려보내기" on the earlier question no longer closes the revised change. Velody now tells you when a change was not sent back. The same goes for a change that was to be closed along with another one.
- If a sign-in from a second phone needs admin approval, Settings now says so even when the company account is already connected.

## [1.2.55] - 2026-12-28

### Changed

- The date and time on screen, your arrival time and route signs, dates in your records, counts of decisions and app tasks, and update progress now appear in English too. Velody still gives directions aloud in Korean.
- In settings, connection, sign-in and model problems and the names of models and providers now appear in English too. You can still search for models in Korean.

## [1.2.54] - 2026-12-28

### Changed

- Menus and settings now use English. You can still speak and type in Korean, and Velody answers in Korean.

### Fixed

- If a proposed change is revised while you're deciding whether to apply it, Velody no longer uses your answer to the original question to apply the revision or send it back.

## [1.2.53] - 2026-12-28

### Changed

- Velody's home screen icon is now a pearly droplet without headphones on a purple background.

## [1.2.52] - 2026-12-28

### Changed

- When clearing the screen, Velody now says “처음 화면으로 들어갈게요”. If the song screen stays open, Velody says “노래 화면을 처음처럼 돌려놨어요”.
- When you tap "적용", the change goes live on the server as soon as it merges. Deployment doesn't wait for the app installer to finish building.

### Fixed

- Fixed an issue where, if you asked Velody to compose a song and clear the screen at the same time, it said it had cleared the screen even though it had left it up for the song.
- If the app installer build failed for a change you applied, Velody used to miss telling you that the change had shipped when the next version came out. Velody now notifies you when a version containing that change is released.

## [1.2.51] - 2026-12-27

### Added

- You can schedule tasks for a specific time. Say something like "30분 뒤에 약 먹으라고 알려 줘", "내일 아침 9시에 서버 상태 확인해 줘", "30분마다", "매일", "평일", "매주 월요일", "매달 25일", or "12월 30일에 9시부터 6시까지 한 시간마다" to schedule a task. At the scheduled time, Velody reminds you or an agent does the work and tells you the result.
- Say "예약해 둔 거 뭐 있어?" to see your scheduled tasks on screen. Say "서버 확인 예약 10시로 바꿔 줘" to reschedule a task or "예약 취소해 줘" to cancel it.
- Velody asks for confirmation on screen before scheduling a task that sends a message to a tab or includes details you didn't mention. You must grant read access for scheduled tasks that read your email or calendar. As before, if a scheduled task tries to change something outside Velody, you'll be asked to confirm with a button at that point.
- If you say "하지 마" about scheduling, canceling, or rescheduling a task, Velody won't do it. Asking for the same schedule again leaves only one copy. If you change only part of the timing, the original start time stays the same.
- If your phone is disconnected, Velody holds reminders for up to 12 hours and delivers them when it reconnects. Reminders can't wake you up like a phone alarm. If a task is more than 30 minutes overdue because the workstation was off, Velody tells you it was missed instead of running it late. For recurring tasks, it also tells you when the next run is due. Tasks assigned to an agent can repeat at most once every 10 minutes (this limit doesn't apply to reminders). If the previous run hasn't finished, the agent skips that occurrence.

## [1.2.50] - 2026-12-27

### Changed

- You can store background textures for images on a NAS. Velody uses the NAS only if you enable it in settings. If the NAS doesn't respond, only the affected image is omitted; the display and screen casting continue to work.

### Fixed

- Fixed an issue where running `git pull` in the server's working directory prevented the server from restarting on the next deployment, leaving old code running with the new UI. Velody now decides which services to restart by comparing the new version with the version each service is actually running, not the version on disk. If the new version fails to start, the service rolls back to the version it was running.
- Fixed an issue where deploying a new version while casting your phone's screen to the presentation display interrupted the cast. Deployment now waits until casting ends.

## [1.2.49] - 2026-12-27

### Fixed

- When asking for permission to run a command or save a file, Velody now stops the approval request if it reads the code or command back verbatim apart from changes to whitespace.
- If another change had merged first when you tapped "적용", a failed check could send your change back through the entire fix process. This happened because the new version number was missing from the bug log. It's now recorded there too.
- Fixed an issue where tests run on this computer could delete Velody's images or call a live model. Tests can no longer write to Velody's data directory or connect to live services.

## [1.2.48] - 2026-12-27

### Fixed

- Uncommitted work in the server's working directory no longer causes deployment to fail immediately. Deployment now waits for that work to be cleared and reports which files are blocking it if the wait times out. It also waits if the working directory is on a different branch or has commits that aren't on origin/main. Local changes identical to the new version don't block deployment, and neither other staged changes nor files ignored by git are overwritten. All waits share a single configured time limit (12 hours by default).

## [1.2.47] - 2026-12-27

### Changed

- Velody no longer asks for permission at every step when remotely operating a connected Android phone to check how things work. On the Velvet phone, Velody opens apps, reads the screen, and taps through the apps without asking permission. On other phones, you only need to grant permission with a button once at the start of each task. On any phone, Velody asks again only before actions that are hard to undo, such as sending a message, making a call, deleting something, or making a payment, and before tapping an unlabeled item it can't identify. As before, if a command uses a format Velody doesn't recognize, Velody asks about each such command.

## [1.2.46] - 2026-12-27

### Fixed

- You can now use the pause and track navigation buttons even if a question pops up while a song is playing.

## [1.2.45] - 2026-12-27

### Fixed

- Once you tap "적용", a backlog of checks no longer causes the change to be marked as failed. Velody waits for queued or running checks to finish. As before, if a check fails, the change goes back to its author for fixes. Velody only notifies you if GitHub hasn't responded for 10 minutes.
- Tap ‘앱 작업’ to see tasks in progress and the status of each one. Opening the list doesn't approve or run any tasks.
- Fixed an issue where a full-screen photo kept its old size and Velody overlapped the scene when you rotated, folded, or unfolded your phone. The fix also applies when casting to a large screen.

## [1.2.44] - 2026-12-27

### Added

- We document the cause of each bug fixed to date and the check that prevents it from recurring in `guards/`. CI checks these records. Of the 196 bugs, 181 have checks. CI also blocks new fixes that aren't documented there.

### Changed

- If an external program called by the server doesn't respond, the server now stops it after the configured timeout. Errors that used to pass silently are now logged.

### Fixed

- Fixed an issue where losing the graphics connection could leave a white patch where large text had been, obscuring the reply.
- The error count for proposed app changes now includes previously uncounted errors, such as having to sign in again.
- Fixed an issue where a task to listen to a song could disappear before it finished.
- Fixed an issue where Reality View drew the hood of your own car as another car ahead of you.

## [1.2.43] - 2026-12-27

### Added

- Tap a date in the Conversation Support history to open **하루 요약**, a summary of that day. It brings together conversations that took place around you that day, describes what happened in chronological order, and lists tasks separately. The day's records appear below so you can read exactly what was said.
- The first time you open a daily summary, the model on this computer (the one selected under "대화 요약") generates and saves it. The summary is regenerated only when there's more conversation to include. Deleting the day's records also deletes the summary.
- If you have more than 60 entries, tap "이전 기록 더 보기" to see older ones. Previously, the list showed only the latest 60.
- As before, only text is saved, not audio.

## [1.2.42] - 2026-12-27

### Added

- Say “서울역까지 안내해 줘”, “가까운 주유소로 길 안내해”, or “걸어서 안내해 줘” to start navigation. A full-screen 3D nighttime map with buildings follows you from behind. The next turn appears at the top, with your arrival time and remaining distance at the bottom. When you unfold your Fold, the directions panel moves to the left.
- Velody announces each turn twice: once in advance and once as you approach it. You'll hear directions even if you've muted the microphone, and the microphone goes back to mute after each announcement. If you go off route, Velody finds a new route. When you arrive, it tells you and ends navigation. It also answers “얼마나 남았어?” right away.
- To end navigation, say “안내 그만”, tap “안내 종료” on screen, or tap “중지” in the notification. The screen stays on during navigation, and directions continue even if you switch to another app. During navigation, your phone sends its location at 1-second intervals, which uses more battery power.
- Mount your phone with the rear camera facing the road to switch to Reality View. The map drops to eye level. Cars, people, bicycles, traffic lights (including the color currently lit), and lane markings detected by the camera appear in 3D at their actual positions and move as they do in real life. A small camera preview appears in the upper right. Tap “지도” to return to the overhead map. Velody asks for camera permission the first time. No photos are saved.
- Reality View requires the new `velody-eyes` service. On the workstation, run `tools/eyes/install.sh`, then start the service with `systemctl --user enable --now velody-eyes`. If you don't enable it, you'll only see the map.
- Velody automatically detects whether you're driving or walking. If your phone is connected to your car's Bluetooth, you're moving fast, or your destination is far away, you get driving directions. For nearby destinations, you get walking directions. Velody switches modes when you get in or out of a car, even during navigation. You can also choose a mode with the “걸어가기”/“차로 가기” buttons on screen.
- Routes and maps use OpenStreetMap data. They don't account for live traffic, and arrival times assume no traffic. Some business names in Korea may be missing. Older versions of the app only show the route without following your position, so update the app.

## [1.2.41] - 2026-12-27

### Added

- Use the speaker button next to the microphone to choose from three voice feedback modes. Each tap cycles to the next mode in this order: 상시 (always on), 헤드셋만 (only when a Bluetooth headset is connected), then 뮤트 (mute). Your choice is remembered when you reopen the app. This doesn't affect the microphone or audio from music or videos.
- These modes let you keep Velody quiet. In 뮤트 mode, or in 헤드셋만 mode with no headset connected, replies appear as text. Swipe to read long replies and tap to dismiss them.
- Use 뮤트 wherever you need complete silence. In 헤드셋만 mode, if your headset disconnects, Velody stops speaking and continues the reply as text, but you may briefly hear its voice through your phone just as the headset disconnects.
- 헤드셋만 mode requires the "주변 기기" permission to detect a headset. Without it, replies appear only as text.
- Wired earphones, speakers, and cars don't count as headsets.

### Fixed

- Work on app changes continues even when your phone isn't connected. Building, reviewing, fixing, and releasing new versions all continue even after the server restarts. As before, Velody asks whether to apply each change and doesn't apply it until you answer.
- When you open the app, Velody notifies you once about work completed while you were away. Previously, you could miss these notifications after 30 minutes or a server restart.
- Work on other changes continues even when Velody postpones an announcement because someone is nearby.
- Fixed an issue where the lyrics font would change partway through a song if Velody couldn't find a photo for it.

## [1.2.40] - 2026-12-27

### Added

- You can now use the service logs to check whether Conversation Support is working. They record whether audio came in from the microphone, whether speech was transcribed (and why it was discarded, if applicable), which card was selected, why it was withheld if it wasn't shown, and whether it was sent to the screen. When you turn Conversation Support off, the logs show the totals on one line.
- The logs contain only lengths, counts, types, and elapsed times. They don't include what was said or the contents of cards. See `docs/conversation-support.md` for how to view the logs.

## [1.2.39] - 2026-12-27

### Added

- For each app change, 2 model reviewers on this computer look for defects before Velody asks for your approval. The author of the change makes one pass through the findings to check and fix them. Velody always asks whether to apply the change. If any findings remain unaddressed or the review couldn't be completed, Velody says so when asking and gives the reason on the card. Review details aren't posted to the public repository.

### Changed

- If you retract or postpone a request, as in "화면 글씨 키워 줘, 취소" or "나중에", or ask for two things at once, Velody asks you first instead of starting an app change right away.

### Fixed

- Velody no longer fetches a map of your current location while preparing the next question in advance. It fetches maps only when you ask.
- If you say "3D로 보여주지 마", Velody doesn't create a 3D model.
- When you point to a photo on screen and ask to see it in 3D, Velody builds the model from that photo even if an older 3D model has the same name.
- Fixed a rare issue where Velody said it couldn't find the photo if the 3D model was ready first.

## [1.2.38] - 2026-12-27

### Changed

- From 11 p.m. to 8 a.m., automatic app task updates (prompts asking whether to apply a change, new releases, and unfinished work) appear only on screen. Velody doesn't announce them or ask questions aloud, and doesn't announce them in the morning either. Items needing a decision stay under the “결정해야 할 것” indicator. The rest remain on cards until you dismiss them.
- Even at night, Velody still replies aloud when you speak to it or tap something yourself.
- “벨로디, 승인” works only for questions with two buttons. Speech that starts within 1 second of the question appearing or is picked up while Velody itself is reading that phrase aloud won't trigger a button press.

### Fixed

- Even if it takes more than 9 seconds to find a photo, cut out the subject, and check for people, Velody now creates and shows the 3D model instead of saying it couldn't find one.
- When you say "3D로 보여 줘", Velody no longer uses the object's name just to look up information and then forgets to create the 3D model. If it can't make the model, it tells you.

## [1.2.37] - 2026-12-27

### Added

- When approval buttons are on screen, saying “벨로디, 승인” has exactly the same effect as tapping the first button (네, 바로 적용, 지금 업데이트, etc.). The phrase also appears on the question card.
- This doesn't work for multiple-choice questions or questions about sending a change back. The first button is activated only if it means “네”.
- Saying “승인” without Velody's name doesn't count as a tap. Neither does saying the phrase while a song or video is playing, saying it just after speaking to someone else, or typing it instead of saying it. Velody doesn't distinguish between speakers' voices.

## [1.2.36] - 2026-12-27

### Added

- For a photo on screen, an image with its background removed, or an object you've just searched for, say "3D로 보여 줘" or "이거 3D로 변환해 줘". Velody creates a 3D model on the workstation and shows it to you. The cutout appears first, then turns into a 3D model in the same spot within 1 minute. You can rotate it with your finger.
- The model is Pixal3D (MIT). We compared it with TRELLIS.2 using 4 photos from search results and chose the one that preserved the orientation shown in the photos and didn't turn a pink character black. Dark colors can look bluish or blotchy.
- Velody doesn't turn photos of real people into 3D models and explains why. The AI estimates what the unseen back looks like, so the source line identifies the 3D model as AI-generated. Small text can look blurry.
- This feature requires the new `velody-solids` service. On the workstation, run `tools/solids/install.sh`, then start the service with `systemctl --user enable --now velody-solids`. If you don't enable it, the photo stays flat.

## [1.2.35] - 2026-12-27

### Fixed

- If a lesson review comes back empty or invalid, Velody reviews the lesson again. If the second result is still incomplete, Velody won’t start the explanation.
- Rounding no longer causes the stage performance log to miss gaps of more than 33 milliseconds between frames.

### Removed

- Removed the bridge’s unused `GET /sessions` endpoint.

## [1.2.34] - 2026-12-27

### Changed

- When you ask Velody to change the app, work starts right away without the follow-up question “‘…’ 이렇게 할까요?” As before, you decide whether to apply the changes by pressing a button. Velody still asks first if it heard the request while audio from a song or video was playing, or if you take back the request or sound unsure, as in “하지 마” or “괜찮을까?”
- When a task reaches an important decision only Boss can make, Velody now presents two to four options as buttons and continues with your choice instead of just asking aloud and stopping there. You can also say the number or the option itself.
- For tasks you assign, Velody asks you to choose by button only when necessary. It doesn’t ask about cleanup such as deleting temporary files.
- For products found through a web search, Velody shows actual product photos from the search with only the backgrounds removed, rather than generated images. When recommending several products, Velody shows up to 3 photos side by side with the product names.
- Velody uses generated images only to explain concepts or abstract ideas. On screens that feature products, Velody neither draws illustrations nor replaces photos.
- If a search turns up a photo of the subject, Velody displays it prominently in place of a large generated illustration, even when the answer includes other facts such as news or prices. Charts and lists still use that space as before.
- For subjects other than products, such as animals, food, and people, Velody also shows real photos from search results with only the backgrounds removed. It leaves images intact when the background is part of the content, as with artwork, landscapes, interiors, screens, posters, and logos. If it can’t remove the background in time, it shows the original photo.
- Velody doesn’t generate images for answers that include photos, videos, or maps from search results. If you ask to change a photo, Velody still changes it as long as it isn’t a product photo.

### Fixed

- Tapping "누르기 결정 N건" at the top of the screen used to do nothing. It now reads "결정해야 할 것 N건", and tapping it lists all pending decisions. Tap an item and Velody asks whether to apply it. Opening the list alone doesn’t apply anything.
- When you ask Velody to look something up and report back, it starts researching right away without asking for confirmation because the task doesn’t change anything. On December 26, Velody mistook "탭 디자인 소식" for an instruction to a Rex tab and waited for a button press.
- Velody also skips confirmation when you ask it to look further into something you just heard by saying "그거 더 알아봐 줘" or "더 알려줘".
- As before, Velody asks for confirmation before sending anything to a tab, deleting or changing anything, or letting a task that has read a file or tab access the internet.
- If a download failed while Velody was fetching a song in advance or rebuilding the stage for a song already playing, Velody counted it as an error of its own and asked whether to fix it. When YouTube won’t provide a song, Velody now logs just one warning and no longer counts it as an error.
- Playback commands canceled or stopped while disconnected no longer run when the connection is restored. Velody keeps task completion notifications separately.

## [1.2.33] - 2026-12-26

### Changed

- Phones with listed addresses can connect without a token. If you put your phone’s Tailscale address in `~/.config/velody/trusted-nets` on the workstation, you can leave the token blank in the app settings. Unlisted devices still need a token even on the same tailnet, and if the file is missing, all devices need a token. Other web pages opened on a listed phone can’t connect without a token.
- Opening the Archive requires a token even on a listed phone.

### Fixed

- Velody no longer sends a request with settings the Claude model doesn’t support and then retries the request.

## [1.2.32] - 2026-12-26

### Added

- When you ask Velody to change the app, the coordinator first compares your request with work already underway. If it’s the same task, the coordinator adds the request to that task’s conversation and PR. If the match is unclear, it asks "그 작업에 더할까요?" If it’s different work, it creates a new task. On December 26, work on the same topic was split across two tasks.
- The count of tasks awaiting a decision appears at the top of the screen as "결정 N건". Ask "결정할 거 뭐 남았어?" and Velody shows them one card at a time. Even a blocked task stays on the list as long as its PR is open.
- Velody checks open PRs every 2 minutes. If the PR at the front of the decision queue conflicts with main or fails a check, Velody fixes it before asking you. It resolves conflicts immediately when only the version number and changelog overlap. If you’ve already agreed to apply a change, Velody runs the checks and applies it without asking again.
- Velody development tabs close automatically once the run finishes and the results are recorded.

## [1.2.31] - 2026-12-26

### Added

- The new Archive automatically saves your conversations with Velody and the tasks you assign. Tap the box icon at the top right of the screen or say "보관함 보여 줘" to open it. You can search by keyword on the screen, and the icon shows how many tasks have finished since you last opened the Archive. Task history starts with this version.
- You can open documents saved by your tasks directly from the Archive. It supports PDFs, Word, Excel, PowerPoint, web documents, text, and images. The Archive doesn’t keep documents from tasks that read your mail or calendar.
- Web documents open in a preview that doesn’t run scripts.
- Conversations in the Archive appear as speech bubbles, with the most recent exchanges at the bottom.
- Say "어제 얘기한 거 팟캐스트로 만들어 줘" and Velody turns the archived conversation into a podcast with two hosts discussing it, then plays it for you. Say "그 팟캐스트 다시 틀어 줘" to hear it again.
- Podcast audio plays through a temporary URL that expires.

### Fixed

- Adjusted the layout so the Archive icon doesn’t overlap the task queue, the casting indicator, or the close buttons on questions and cards.
- Velody no longer reports success if it couldn’t save a document or couldn’t confirm that it was saved.

## [1.2.30] - 2026-12-26

### Added

- If YouTube won’t provide a song to this computer, Velody automatically retrieves the cookies from the signed-in YouTube session in the ego lite browser on the Mac and uses them to download the song. It fetches the cookies again when they go stale. It leaves manually exported cookie files untouched and doesn’t use this account for overnight choreography learning.

## [1.2.29] - 2026-12-26

### Changed

- Velody now shows lyrics even when it can’t fully verify them. It picks the lyrics that came closest to passing verification and analyzes the vocal waveform to align each line with where it’s sung. It leaves gaps where no one is singing and replaces the lyrics if it finds verified ones later. On December 26, "Tick-Tack" played without lyrics.

## [1.2.28] - 2026-12-26

### Changed

- When a task asks for permission to run a command or save and send a code file, Velody explains in plain language what the command or code does instead of showing it verbatim. The explanation also covers anything it deletes and any data it sends outside the computer or receives from elsewhere.
- If Velody can’t produce an explanation, it doesn’t ask for permission or carry out the action.

## [1.2.27] - 2026-12-26

### Fixed

- Fixed an issue where Velody never found lyrics if a lyrics site listed the song only under a different title, such as its English title. Velody now looks for that alternate title in the titles of web search results and searches again. On December 26, "체포하겠어" played without lyrics.
- If lyrics from a single source narrowly failed a check against the audio, Velody wouldn’t show them even if it later found matching lyrics from two sources. Velody now checks again using the lyrics from both sources and shows them even if they arrive late.

## [1.2.26] - 2026-12-26

### Added

- On Android 17 or later, turn on 설정 → 발표 → 화면 송출 and select just the Velody app to send video and audio to the presentation screen without ADB. You can still press and hold the screen to speak while casting.
- When audio plays on the presentation screen, Velody lowers the phone’s volume and restores the original volume when the connection drops.
- To use this feature, update the stage server as well. The presentation server receives video and audio through the `/cast` path on stage.

## [1.2.25] - 2026-12-26

### Changed

- The date, day of the week, and time in 24-hour format appear on one line at the top left. Settings and the battery indicator are together at the top right.
- After 8 seconds of inactivity on the idle screen, the buttons fade away. Touch the screen or pick up the device to bring them back. Indicators for an active microphone, conversation assistance, and casting status stay visible.
- Start casting from Settings. While casting, you can stop directly from the main screen. To turn off Velody, tap ‘벨로디 끄기’ at the bottom of Settings and confirm.

## [1.2.24] - 2026-12-26

### Added

- During a body wave, the motion flows from Velody’s chest through the back and waist to the hips. In addition to the elbows and wrists, each finger joint now moves independently.
- In performances where the choreography, stage movements, parts, and camera work have been reviewed in advance, multiple Velodys with different colors and props dance their own moves in their own formations. Velody still dances solo for songs with missing material or an unfinished review.
- Depending on the song, Velody bursts through a pixelated screen, soars above the clouds and falls back down, or dances among the coral with schools of fish.
- Velody saves the moves, verified lyric timings, and album cover for reuse the next time it stages the same recording.

## [1.2.23] - 2026-12-26

### Changed

- During a conversation, when Velody isn’t speaking, playback processing pauses until the next voice audio arrives. The phone also does less computation when playing speech or determining whether you spoke over a song.
- The song screen recalculates camera positions and object sizes less often. Screen resolution and effects haven’t changed.

## [1.2.22] - 2026-12-26

### Changed

- Velody dances at a fixed size throughout each scene. The camera moves to bring Velody closer or farther away. Velody only changes size to match a world of a different scale when passing through a doorway or across a table into that world. Previously, Velody’s body size and the lens kept changing independently of the camera’s movement.
- Velody first decides where to stand and when to move on, in time with the song’s verses and bars. The camera follows a little behind. Instead of making Velody sidestep the lyrics, the scene places lyrics and objects out of Velody’s path. Velody moves slowly when covering long distances.
- When Velody invites you to sing along, the camera stays almost still. The words Velody calls out start beside Velody’s face and fit entirely on the screen.
- On the idle screen, a tiny Velody hides in the scenery. At night, Velody fishes for stars from a crescent moon. By day, Velody peeks out from behind a cloud or a paper boat. Tap the screen to bring Velody back to the center.
- The same picture fills the screen edge to edge even when you fold or rotate the phone.
- The lighting and scenery on the idle screen change with the weather, temperature, sunrise, and sunset. In the web settings, you can choose how often Velody draws a new picture.

### Fixed

- Fixed an issue where Velody passed right through objects on the ground during songs. The route planning didn’t check for objects, so Velody went straight through anything between one position and the next.
- Fixed an issue where Velody shrank too early on a long run to the door to the next scene and looked tiny for several seconds. Velody now shrinks at the door as the camera moves in and stays on the ground throughout the run.
- Fixed a white paper border that sometimes appeared around the idle screen’s background image. Velody now draws the scenery extending beyond the edges of the screen from the outset and crops away any remaining border before showing the picture. This works whether the phone is folded or unfolded, in portrait or landscape.

## [1.2.21] - 2026-12-25

### Changed

- When the phone gets hotter than 45°C, the number of frames drawn on the song screen in 1 second drops from 60 to a steady 30. A hot phone couldn’t draw all 60 frames, so playback stuttered at irregular intervals. Velody also lowers the level of visual detail by one more step and stops the small bars next to the song information. When the phone cools below 42°C, the frame rate returns to 60. Other screens are unchanged.

### Fixed

- Expanding the playlist now shows album covers even for songs you haven’t played yet. Previously, covers appeared only for songs you’d played at least once.

## [1.2.20] - 2026-12-25

### Added

- Tap the album cover at the top left to open a translucent playlist. Swipe up and down to see songs you’ve heard and songs in the queue. Tap a song to play it right away or return to the current song.
- The stage now has 24 textures to draw on, including wood grain, fabric, and stone. If none suits a scene, Velody draws a new one. Textures are stored separately from songs for reuse. Every day at 3 a.m., an in-house vision model sorts new and existing textures by material, color, pattern, and use.
- In outdoor scenes, the song determines the shape, direction, intensity, and timing of changes in rain, wind, snow, sunlight, and clouds.

### Changed

- Velody stretches arms and legs farther when dancing and bends elbows and knees more smoothly. Velody’s feet are shaped like rounded drops of water.
- Velody now has five fingers on each hand. Each thumb bends in two segments and the other fingers in three. Every finger on both hands moves independently, following the movements picked up from the choreography video. When inviting you to sing along, Velody wraps those fingers around the microphone.
- Whatever song you play, Velody now dances with arms, legs, and fingers visible from start to finish. Previously, they appeared only during sections where Velody had learned the choreography and at the start of the chorus, so you hardly ever saw them in songs where Velody hadn’t learned the dance. They stay visible when you pause the song or Velody invites you to sing along. When the song ends, Velody returns to the usual water-drop shape.
- At the start of a song, the album cover appears large for about 2 seconds, then shrinks into the top left corner. It shrinks sooner if the first lyric comes in early. The microphone at the bottom center and the square stop icon on the right sit in round buttons the same height as the playback panel.
- The camera follows the choreography from the sides and behind as well as from the front. Instead of zooming in or turning Velody on every beat, it moves in slowly for key moves, softly blurring only the distant background as it does so.
- Rippling water, wet floors, wood, metal, and plastic now reflect the lighting and surrounding scenery differently according to the material.
- The phone does less rendering work while a song plays. As the phone warms up, Velody starts reducing visual detail in small steps sooner than before.

## [1.2.19] - 2026-12-25

### Changed

- While casting, the presentation computer plays the phone’s audio. Velody treats its voice as coming from the room speakers and doesn’t mistake its own voice from the computer for Boss speaking. The phone’s microphone stays in use. You can’t interrupt Velody by speaking while Velody is talking.
- Every time you play a song, Velody looks up the lyrics again and creates a fresh setting and staging (colors, art style, dance arrangement, sing-along, and Korean translation). It neither reuses nor saves what it created before. The only things it saves are the choreography keypoints learned from video. Even if you say "처음부터 다시 틀어 줘", Velody creates everything anew. That’s why even a song you play often starts in a simple setting, just like a song you’re hearing for the first time.
- Velody deletes downloaded music, images it found or drew, and scene records 24 hours after creation. Previously, it deleted only items no one had opened for a day, so frequently used items stayed indefinitely. For items that may still be in the current playlist or on screen, Velody waits until two hours after their last use to delete them. As before, Velody deletes songs it composed for you if you haven’t listened to them for a day. It also picks the songs that play after your requested tracks end from songs downloaded within the past day.

### Fixed

- Fixed an issue where a song requested by voice played for about 1~2 seconds, cut out for about 1 second, then resumed. As the song started and the conversation closed, the phone switched audio from the speaker to the earpiece and back, causing two brief silences. Velody now turns off call audio mode before releasing the speaker selection, so the audio never leaves the speaker.
- Opening the phone’s screen on a computer under the same device name no longer freezes the phone’s display. The computer now just mirrors what the phone displays.
- If you leave the Velody app while casting, the presentation screen detects it and doesn’t show other apps.
- Fixed an issue where lyrics never appeared for songs that played after your requested tracks ended, no matter how long you waited. Velody now looks up lyrics for those songs too. If a song has already started, the lyrics appear at the current point in the song as soon as Velody finds them. On the evening of December 25, seven songs ending with "빨간 맛" played without lyrics.
- Fixed missing lyrics for songs with frequently repeated choruses, such as "Billie Jean" and "Smooth Criminal". When checking the lyrics against the audio, Velody compared them with a version that shuffled the lines, but those songs were nearly the same even after shuffling. Velody now compares against a version that shuffles the words instead.
- Fixed an issue where lyrics found late could go to a different stage that wasn’t visible and never appear for the rest of the song.

## [1.2.18] - 2026-12-25

### Added

- Answers with numbers now include charts, whether you're asking about the weather, wind, chance of rain, exchange rates, market prices, or how people compare in height or age. The app, not the model, plots the exact values it found and includes a scale and sources. If there are no figures to back up a chart, the app doesn't draw one.
- The walls and floor of the song space now have the textures of materials such as stone, wood, fabric, and asphalt. The colors still match the song.

### Changed

- The first part of the big screen appears sooner. For questions that just ask for numbers, such as the weather or an exchange rate, the text and chart appear as soon as the values come in. For other questions, the model writes only a short answer and the app handles the layout and styling.

### Fixed

- Fixed a problem where asking about the wind brought up a picture of a temperature curve. If the model draws a picture that looks like a chart, the app keeps it off the screen.
- Fixed a problem where the model answered questions like "누가 더 커?" by subtracting figures it made up from memory. Calculations now use only numbers you gave Velody or that Velody looked up.

## [1.2.17] - 2026-12-25

### Added

- Subtasks now appear as pills at the top of the stage screen. You can tell which tasks have a button to press, which are in progress, and which are waiting their turn. Completed tasks drop off the list.
- If the tasks don't all fit on one line, the rest are grouped by status and count, as in `대기 2개`. If the hidden tasks have different statuses, only the count appears, as in `+3`.

## [1.2.16] - 2026-12-25

### Added

- The model picker now has a separate "대화 지원 카드" setting. The model selected under "화면 만들기" creates the big screen, while the model selected here creates Conversation Support cards. The default is Claude Sonnet 5.6, which writes cards quickly.

### Fixed

- Fixed a problem where photos silently disappeared if you chose a slow model for "그림과 영상 보기". The app now tests the model with a full-size image. If the model can't identify it correctly within 4 seconds, the app explains why and leaves the selection unchanged.
- Fixed a problem where choosing a Claude model for "그림과 영상 보기" could leave Velody unable to select photos or cause it to miss them frequently.

## [1.2.14] - 2026-12-25

### Changed

- Velody now dances solo even on group tracks. Instead of appearing separately in front of the song screen, Velody finds a spot onstage clear of the lyrics. Velody's hands are now rounded like short mittens, and Velody dances on two little feet instead of legs.
- Velody's feet and body no longer sink into the floor when leaning over or landing. The shadow follows the stage lighting and fades beneath Velody's feet during jumps.
- When a song starts, the album cover appears large, then moves to the upper left. The song title, artist, and release date, if confirmed, appear alongside it. Tap the screen to pause or resume, or choose the previous track, next track, shuffle, or repeat one. Tap ‘노래 종료’ to return to the conversation screen.
- When the song you requested ends, Velody recommends a song from your library and plays it next. Velody gets the next track ready while the current one plays.
- The screen now shows a clock with the date, day of the week, AM or PM, and seconds, along with a battery icon. Choosing ‘벨로디 끄기’ turns off the microphone, stops music, closes connections, and stops location updates. Velody stays off until you turn it back on yourself.
- If you allow location access, Velody checks the weather about every 7 minutes. The screen shows rain and splashes, showers, lightning, accumulating snow, blizzards, and driving rain with strong winds. The idle screen changes with the local sunrise and sunset and occasionally features a local landmark or specialty.
- You now turn phone mirroring on and off from the phone itself. Tap “송출” in the upper right of the screen to move the presentation to the phone screen slide and mirror your phone. Tap again to hide it. While mirroring is off, nothing on your phone goes to the presentation screen. Mirroring starts off each time you reopen the app.

## [1.2.13] - 2026-12-25

### Changed

- Conversation Support cards appear sooner. Verification now takes about 3 seconds instead of about 6 seconds (with Sonnet selected for "화면 만들기"). Velody no longer asks twice what to look up, and we've removed the step that summarized the text it found.
- Velody used to wait 6 seconds before reviewing a short remark. It now does so as soon as there's been 2 seconds of silence.

### Fixed

- Fixed frequent calculation errors in Conversation Support. The model now writes only the expression, and the app does the math. The card shows both the expression and the result.
- Fixed a problem where cards appeared to present verified information even when the sources didn't support it. Velody now searches again and leaves the card off the screen if it still finds no evidence.
- Fixed a problem where Conversation Support didn't understand questions like "여기서 부산역까지 얼마나 걸려?" and "근처에 약국 있어?".

## [1.2.12] - 2026-12-25

### Changed

- Conversation Support cards appear sooner. Verification now takes about 6 seconds instead of about 10 seconds, with no loss of accuracy. Cards no longer wait for photos. Each photo appears beside the explanation as soon as Velody finds it.

## [1.2.11] - 2026-12-25

### Fixed

- Fixed a problem where Velody turned down calendar or email requests while busy with another task, saying "그때 다시 말해 달라". Velody now queues the request, starts it when the current task finishes, and lets you know it's been assigned and will start then. The same applies when you give permission by pressing a button. On the morning of December 25, when you made the correction "예배는 10시 반인데 8시 30분까지 가야 돼", Velody rejected it simply because there was another task that hadn't even started yet.
- Tasks that read your calendar or email can't run alongside other tasks. For the first 5 minutes after one starts waiting, newly assigned tasks go behind it so Velody can act on what you just said as soon as the current task finishes. If it's still waiting after 5 minutes, Velody stops holding back new tasks. The screen shows "맡겼다. 다른 일이 끝나야 시작할 수 있어서 차례를 기다리는 중" and changes to "맡아서 준비하는 중" when the task starts.

## [1.2.10] - 2026-12-25

### Changed

- Conversation Support cards now appear only after verification is complete. Velody doesn't show explanations it couldn't verify. If you ask a question directly, the title and "찾는 중" appear right away, and the explanation fills in once verified. Calculations, decisions made in meetings, and past conversations still appear immediately.
- Velody also checks the web for cards that correct a wrong year or distance.

### Fixed

- Fixed a problem where Velody didn't check for scheduling conflicts when adding an event even after you reconnected a Google Calendar that had lost its connection.

## [1.2.9] - 2026-12-25

### Changed

- Conversation Support now always checks the web for term definitions on cards. The same goes for answers to questions you ask directly. Cards show "확인 중" during verification and a note at the bottom if Velody can't verify the information. Velody answers questions about calculations and past conversations right away without a web search.

## [1.2.8] - 2026-12-25

### Fixed

- Fixed a problem where saying "그거 지워" after a calendar or email change, or tapping "네" on a suggestion to edit an event, sent the request to a task that couldn't read the calendar. Velody would then tell you that an event was still there when it didn't exist. These requests now go to a task that can read the calendar and email, so Velody checks what's actually there before answering.
- Tasks that can't read the calendar no longer rely on recent conversation alone to say what's on the Boss's schedule or suggest changes to it.

## [1.2.7] - 2026-12-25

### Fixed

- Fixed a problem where saying "펠리스 나비다 틀어 줘" didn't play the song. On Christmas morning, YouTube suspected this computer was a bot and withheld song files for two hours (06:02~08:03). The cause was the large number of requests made to YouTube overnight while learning choreography. Velody was already using yt-dlp to download songs.
- Added a way to download songs even while YouTube blocks this computer. If you put a file containing your YouTube login cookies at `~/.config/velody/youtube-cookies.txt`, Velody uses that account for downloads only when YouTube blocks the request. Without the file, downloads remain unavailable during a block. This is documented in the [README](README.md#1-workstation).
- Fixed a problem where Velody said only "받아 오다가 막혔다" when YouTube wouldn't provide a song. Velody now says "유튜브가 이 컴퓨터에 노래를 주지 않고 있다". It no longer requests the same song a second time from the command line.
- Fixed a problem where overnight choreography learning kept making requests even after triggering a YouTube block. If YouTube blocks a request, Velody makes no more requests that night and doesn't count songs it couldn't learn because of the block as learning failures.
- Prevented lines that yt-dlp couldn't read in the cookie file from ending up in the logs along with their cookie values.

### Changed

- Overnight choreography learning now ends at 5 AM instead of 7 AM. Since it takes two hours for YouTube to lift a block, this keeps the block from still being in effect when you play music in the morning.
- Overnight choreography learning doesn't use the Boss's YouTube account (the cookie file). Velody uses the account only for songs the Boss requests, and only when YouTube blocks the request.

## [1.2.6] - 2026-12-25

### Added

- During a presentation, you can mirror the phone's Velody screen on the big screen (`/?watch=<기기 이름>`). The big screen follows along when you rotate, fold, or unfold the phone, and sound comes only from the phone. Tapping a question on the big screen is equivalent to pressing a button on the phone, so you can only do what those buttons allow. Conversation Support cards and transcripts don't appear on the big screen.

### Changed

- Glimmer on this computer now handles card selection and summaries for Conversation Support by default. No external model takes over if Glimmer can't answer. Velody still uses the web and the model selected under "화면 만들기" to look up information and fill in the cards.
- Glimmer misses far fewer useful cards. In a test that inserted previously unseen conversations into the middle of a meeting, missed cards fell from 20 to 2 out of 153, and unnecessary cards fell from 9 to 3 out of 120.

### Fixed

- Conversation Support no longer relies solely on the model's memory for information about people, companies, or places, or for answers to questions. It now always looks up and verifies the information.
- Fixed a problem where Velody looked up its own name when asked "벨로디 그게 뭐야?" during Conversation Support. If you're referring to something mentioned earlier, Velody explains it. If there's no clear reference, Velody asks what you mean.

## [1.2.5] - 2026-12-25

### Fixed

- Fixed a problem where the group dance moved offscreen during full-song choreography. While the routine runs, Velody stays at the bottom of the screen to dance instead of moving around the stage. If the lyrics being sung overlap the dancers, the stage behind them shifts up to keep the lyrics above them. Velody still moves onto the stage for sing-along sections.
- Fixed a problem where opening a new screen while a song was playing made that song's choreography disappear.

## [1.2.4] - 2026-12-25

### Fixed

- Fixed a problem where asking about something else during a song replaced the music video with the answer screen and never brought the video back. The answer now appears on a card over the song screen, and the song keeps playing. The card disappears automatically once you've had time to read it. Swipe to dismiss it immediately, or touch it to keep it on screen. Clearing the screen or starting another song also removes the card.

## [1.2.2] - 2026-12-25

### Fixed

- Fixed a problem where the screen showed "넣었어요" even if you tapped "아니요" to decline adding an event. The screen now reports only what actually happened. It no longer says "넣는 중" before you approve.
- Fixed a problem where Velody interrupted people nearby talking to each other when one said something like "고마워. 나는 …". Velody now revisits its initial judgment based on the opening words if the speaker keeps talking.
- Fixed a problem where Velody sometimes responded just after it had spoken, even though its listening model had determined that the remark was directed at someone nearby, not at Velody.

## [1.2.1] - 2026-12-25

### Fixed

- Fixed a problem where the "대화 지원" indicator overlapped the battery indicator. It now sits on the line below the clock. When Conversation Support is off, the indicator stays hidden while an answer or song is on screen.
- Fixed a problem where values in a table on a card started at different positions from row to row.
- The card asking whether to fix a recurring error now actually appears. In 1.2.0, Velody identified what needed fixing but never asked. Velody asks silently, at most once a day, during the day when it's not in use. When assigning the fix, Velody passes along only the error type and the location in the code, not any speech captured in the error.
- Fixed a problem where the next track could get lost if sent just as the connection dropped, stopping the music after a single song. Velody sends it when the phone reconnects.

## [1.2.0] - 2026-12-25

### Added

- **Conversation Support.** Tap "대화 지원" at the top of the screen or say "대화 지원 켜 줘" and Velody listens to the conversation around you and shows helpful information on cards. Velody makes no sound while this feature is on. Even things Velody was about to say and reports that arrive late appear as cards.
- Cards appear for unfamiliar terms, people, companies or products, and incorrect numbers. Say "이게 뭐야?" and Velody immediately looks it up and answers on a card. The model chooses how to present the answer, such as a photo, a table, a large number, or a comparison.
- During a church service, saying "로마서 8장 28절" brings up the Bible verse, and saying "찬송가 310장" brings up the sheet music. In meetings, decisions and assigned tasks stay on cards. If someone is singing, Velody tries to identify the song.
- Velody uses speech and sounds to recognize the setting. When unsure, it asks once on a card. You can also select the setting yourself or type it in.
- Cards also appear over the song screen. They close automatically once you've had time to read them. Tap a card to keep it on screen or swipe sideways to dismiss it. Velody doesn't treat lyrics from the song playing as conversation.
- Velody transcribes everything it hears. During or after a meeting, you can view, search, and delete the transcript under "기록". When the meeting ends, Velody prepares a summary and a list of action items. It doesn't save audio. The [documentation](docs/conversation-support.md) explains where the transcribed text goes.
- The mute button still turns off the microphone. Muting during Conversation Support pauses transcription, and unmuting resumes it. If you press the screen and speak while muted, Velody answers on a card.
- Velody searches past conversations by meaning. It can answer questions like "지난번에 뭐라고 했지?" and "그때 회의에서 정한 가격이 얼마였지?".
- If you ask Velody to do something it doesn't know how to do, it first looks for a suitable model on Hugging Face and then builds the capability. Every night, it reviews its own recurring errors and asks whether to fix them.

### Changed

- When you approve an app fix, the server-side changes now go live too. Velody waits until no one is using it to apply the changes and rolls back to the previous version if there's a problem. Previously, only the new app went live and the server stayed as it was.

### Fixed

- Fixed a problem where a % sign in a photo description caused Velody to miss every photo of that subject. Velody is also better at finding photos with Korean names.

## [1.1.13] - 2026-12-25

### Changed

- Glimmer, the model on this computer, now handles the jobs Haiku used to do: listening, viewing photos, creating song scenes, and filling in when another model can't answer. The listening model is less likely to mistake people talking to each other nearby for someone talking to Velody.
- You can now select "글리머" in the model picker.

## [1.1.12] - 2026-12-25

### Fixed

- Velody now splits into multiple dancers even for group songs that list two or more artist names, as in "A2O & A2O LITE". Previously, only one Velody danced. There's no need to relearn choreography Velody already knows.

## [1.1.11] - 2026-12-25

### Added

- Velody now dances the full routine from the start of a song to the end, not just the signature moves. Even the positions of Velody's fingers match the dancer's.
- For group songs with multiple singers, Velody splits into up to five copies that dance together.
- From 00:00 to 07:00, Velody picks songs by 92 K-pop girl groups and boy bands and learns their choreography. Velody starts with the latest releases and hits by TOMORROW X TOGETHER, TWS, BESTie, Hearts2Hearts, NewJeans, LE SSERAFIM, and IVE, then works through all the groups, covering their latest releases first and their most popular songs next.
- Models running on this computer select and evaluate the videos and read the dancers' movements. Once processing is complete, Velody deletes the downloaded video and audio files, keeping only the joint coordinates and movements.
- Velody checks whether each new routine matches the music and discards it if it doesn't. If Velody already knows a routine for the song, it keeps that version until it finds a definite match.

### Changed

- If no video features just one dancer, Velody learns by following the person in the center of a group video.
- Velody also relearns familiar routines overnight using the new method.

## [1.1.10] - 2026-12-25

### Added

- You can add, edit, and delete events by voice on both your work Outlook calendar and Google Calendar. A card shows what Velody plans to do, and nothing happens until you press the button. If another event overlaps the proposed time, the card flags the conflict.
- You can delete emails (move them to Trash) or archive them by voice. In Gmail, you can also move messages to Spam. You can't move work email to Spam because the Microsoft 365 connector doesn't allow it.
- You can now send email from your work address, too. If you don't specify an account, Velody sends from your work account. Say "지메일" or "개인" to send from Gmail. File attachments are available only in Gmail.
- Velody uses the Gmail and Google Calendar connectors you've linked to Claude to read and update your Google mail and calendar. If either connection drops, Velody tells you to reconnect it.

### Fixed

- Fixed an issue where Velody replied "지금은 닿지 못했다" when you asked about a period with no events on your work calendar.

## [1.1.9] - 2026-12-25

### Added

- If you set `VELODY_RAON_URL` on the server, the workstation's Raon model writes quick replies. The Mind model still handles replies that require thought and takes over if Raon can't answer. This option is currently off. In tests, Raon was slower than the Mind model and gave inaccurate answers (#198).

### Fixed

- Fixed an issue where "벨로디 목소리 엔진에 연결하지 못했어요." appeared every time you opened a conversation after Haru (the conversational voice model) was removed. To use Haru again, set `VELODY_HARU_WS` on the server.

## [1.1.8] - 2026-12-24

### Changed

- Say "다시 틀어 줘" or "처음부터 다시 틀어 줘" and Velody immediately restarts the current song or the one that just ended, without searching for it. The rest of the queue still plays in the same order.
- When Velody asks whether to go ahead with a request, the question and buttons appear as soon as Velody starts reading the question aloud. If you press a button before Velody finishes, it stops reading and acts on your choice. Velody accepts spoken answers only after it finishes asking the question. If someone nearby interrupts the reading, Velody reads the question once more from the beginning.
- When you say a song title and Velody finds a definite match, it plays the song right away without thinking it over again. If Velody has already said the title during the search, it doesn't repeat it.
- Velody now starts learning choreography at midnight, and storage for learned routines has increased from 600MB to 50GB.
- The number of songs Velody learns signature moves for each night has increased from 8 to 16. Velody goes through the charts in rank order and filters out songs without dance videos in advance. It no longer learns the same routine twice just because the chart lists "뉴진스" and your listening history lists "NewJeans".
- Velody no longer calls you "보스" when speaking. Instead of "보스, 내일은 잡힌 일정이 없어요", Velody says "내일은 잡힌 일정이 없어요".
- The model that takes over when your selected model can't answer has changed from Bunker Flash to Claude Haiku 5.5. This applies to conversations, screen content, song scenes, choreography, lyric translation, image viewing, and delegated tasks. If no Anthropic model can answer, GLM-5.4 takes over. If GLM declines because it's busy, Velody retries within the time limit.

### Fixed

- Fixed an issue where Velody disappeared as a song started, leaving the screen blank for 1–2 seconds before the first scene appeared. Velody now stays in the center of the screen until the first scene is ready, then steps into it as it fades in. Velody stays visible even if you stop the song before the first scene appears.
- Velody no longer mistakes drum, guitar, or band covers for dance routines and tries to learn them. It selects only videos that show the dancer's entire body.
- Small talk in always-on conversation mode no longer ends in silence when the voice engine is off. If the conversation model can't reply, Velody falls back to the Mind model as before.
- Fixed an issue where the stage stayed offscreen for the rest of the song if Velody couldn't read the colors in several consecutive scenes of the official music video (IVE's After LIKE).
- When you're talking in the car, Velody no longer mistakes its own voice coming through the car speakers and back into the car's mic for yours. Even while speaking, Velody still listens for calls and requests such as "벨로디", "그만", and "다시 말해 줘". With the mic muted, pressing and holding the screen makes Velody stop speaking and listen to everything you say, even in the car. These changes take effect once you install the new app.

## [1.1.7] - 2026-12-24

### Added

- When the mic is muted, press and hold anywhere on the screen. Velody listens only while you hold and replies when you lift your finger. The screen border lights up when Velody starts listening and glows brighter as your voice gets louder. Taps, swipes, and two-finger gestures still pass through to the screen as before.

### Changed

- A single mic mute button replaces the toggle between "상시 대화" and "푸시 투 톡". With the mic on, you can keep talking to Velody. With it muted, Velody listens only while you press and hold the screen. If you mute the mic while Velody is answering, it finishes that reply but won't respond to something you said to someone nearby just before muting.
- When the mic is muted, tapping Velody stops the current reply. Tapping no longer starts a conversation, and pressing and holding no longer switches to continuous conversation.
- Muting shuts the mic off completely, so if you speak the moment you press the screen, the start of what you say may be cut off. Wait until the border lights up and Velody will hear you from the first word.
- On connections without echo cancellation, such as Bluetooth speakers, Velody stays quiet while you hold the screen and replies when you lift your finger. That way, a brief pause mid-sentence won't cause Velody to discard what you've said.

### Removed

- Removed the "헤이 벨로디" wake phrase and its setting from the app. Velody doesn't listen when muted and listens without a wake phrase when the mic is on.

## [1.1.6] - 2026-12-24

### Added

- Velody can read your work email and calendar in Microsoft 365. The new "연결" section in app settings offers two ways to connect ([How to connect](docs/connectors.md)). You can sign in directly with your work account on Microsoft's sign-in page or use the Microsoft 365 connection on Boss's Claude account. When you're signed in directly, Velody doesn't ask Claude, so it doesn't use any of your Claude quota. If your sign-in expires, Velody keeps reading through Claude (#182).
  - Access is read-only. Velody doesn't send or delete email or change calendar events. Sign-in details stay on the workstation, never on the phone or in logs.
  - If your company's administrator needs to approve access, the card tells you and lets you share a link with the administrator. Email and calendar access can be approved separately, and Velody starts reading whichever is approved first.
  - Separate switches on the card let you turn email and calendar access on or off. Say "메일 읽지 마" or "일정 읽지 마" and Velody stops reading email or calendar events, respectively, for both Google and work accounts. The card also shows that access is off.
  - If Velody can't read your calendar because your sign-in has expired or you've used up your Claude quota, it explains why instead of saying you have no events.
- When you ask about email, Velody searches both Gmail and your work email and tells you which messages belong to each account (#182).
- While a song is playing, say "네가 화면을 가리고 있어" and Velody moves offscreen until the song ends. Say "저 글자 좀 없애 줘" to hide the lyrics. Velody comes back when you say "다시 나와도 돼" (#184).

### Changed

- Velody checks the connected account first for your work calendar. It uses the URL published by Outlook only if there's no connected account or it can't read the calendar through that account (#182).
- Saying "원래대로 해 줘" resets all the translation, text size, color, and mood changes you requested on the song screen. You can also reset just one setting, as in "글자 크기만 원래대로". If you set the text to its largest or smallest size, it returns to normal after three hours (#184).
- Saying "화면 초기화해 줘" now also clears any text size, color, and mood changes you requested on the song screen. If a song is playing, playback continues with the song screen and stage restored to their original appearance (#184).
- Audio downloads are faster the first time you play a song. In a test with 10 songs, the median download time fell from 7.4 seconds to 1.5 seconds, and each downloaded file was the same size as before. Velody first connects as a device type that YouTube doesn't ask to wait 4–5 seconds. If that method can't deliver the same quality, Velody waits and downloads the file as before. Velody also uses this method to download videos for learning signature dance moves (#156).

### Fixed

- Fixed an issue where starting a song left text, images, and buttons from a reply in progress or a finished explanation on screen until the song ended. Also fixed an issue where Velody's idle screen covered the song display if you started playback after clearing the screen (#184).
- Velody no longer takes complaints such as "글자가 너무 커졌어" as requests to make the text even bigger (#184).
- When news about fixes to the Velody app arrives during a song, Velody no longer covers the stage with an image. Instead, Velody delivers the news by voice and shows buttons (#187).
- If Velody can't do something on the song screen, it now says so instead of claiming it did it (#184).
- Saying "번역은 빼 줘" immediately removes even translations already on screen (#184).
- A quick tap on the orb lets you make just one request. Once Velody replies, the conversation ends even if people nearby keep talking. Velody won't answer them or draw anything on screen in response. You can still ask a follow-up after hearing the reply or call out "벨로디" to get an answer as before.
- If someone nearby talks nonstop while you're making a request, Velody answers your request without waiting for the other person to stop.
- In always-on conversation mode, Velody is less likely to mistake something you say to someone nearby for a question and look it up.
- If it isn't clear that you were speaking to Velody, it won't delegate a task to an agent or show a prompt asking for permission.
- During lessons, Velody no longer breaks off mid-sentence and starts over when it hears someone nearby. It still stops if you call out "벨로디" or make a request.
- While a song is playing, Velody understands comments about the screen such as "글자가 너무 커졌어" and "니가 화면을 가리고 있어" even if you don't say Velody's name (#184).

## [1.1.5] - 2026-12-24

### Added

- Velody can speak directly to the people in front of you. Say "직원들이 신년이라 모였는데 자기소개랑 힘이 되는 인사이트 줄 수 있을까?" or "친구 생일인데 축하 한마디 해 줘" and Velody greets them right away and opens with a joke at its own expense. In the meantime, Velody looks up the company or school you mentioned and uses what it finds to tailor the rest of the talk to that audience. Velody leaves out any numbers and names not in the sources and never brings up Boss's email, calendar, memories, or tabs. The screen shows only who Velody is addressing and one line to remember, both in large type. Laughter and applause don't interrupt Velody, but saying "그만" or "벨로디" or tapping Velody does. For a few minutes afterward, Velody treats anyone who speaks to it as a guest. Drafts, scripts, and messages to send are still handled as delegated tasks. You can choose the model that writes these talks under "언어 모델" in Settings (#177).
- Say "오늘 내 일정 알려 줘" and Velody reads your work Outlook calendar aloud and draws the day's schedule on screen. "내일" and "이번 주" work too. This feature is enabled only if you put the read-only URL published by Outlook in a file on this computer ([How to connect](docs/company-calendar.md)). Velody reads only event titles, locations, and times, and announces only the time for private events. A single day's schedule appears immediately without waiting for the model to draw it. Velody doesn't save the schedule to disk, and for an hour after reading it, Velody uses only Boss's own words for web searches. As before, Velody asks permission before reading email or Google Calendar events and doesn't display them on screen.
- Ask Velody to play an album and it plays the tracks in order. Say "송영주 11집 틀어줘" or, if you've just talked about the album, simply "11집 틀어줘" or "그 앨범 틀어줘". The first track starts right away, and Velody looks for the rest as it plays. Velody skips tracks it can't find (#178).

### Changed

- When you ask about future prospects or for specific insights, Velody now researches the topic right away and presents the results aloud and on screen instead of delegating the work and reporting back later. For questions about a company, Velody looks up the company's current situation and the outlook for its industry separately, so it's less likely to say there's no information. Velody still delegates tasks such as comparing several organizations in a table or writing a report.

### Fixed

- Fixed an issue where, after you viewed Snorlax, a follow-up request to see something else such as "이번에는 파이리 보여 줘" kept bringing up the previous image (#67).
- Say "뮤를 3D로 만들어서 보여 줘" and Velody shows a large 3D model on screen even if you previously asked about height or price. If Velody can't find a publicly available 3D model, it says so (#66).
- Fixed an issue where Velody's body turned black when wearing or taking the form of something large, such as a very tall image (#174).
- When you're wearing Bluetooth earbuds, Velody no longer misses your first word if you speak as soon as you press the orb. The phone's mic starts listening the instant you press and keeps listening without a gap. In always-on conversation mode, once the earbuds' mic starts picking up sound, it takes over during a pause in speech (#178).
- For a single request made with a quick tap on the orb, Velody listens through the mic on the phone in your hand, even if you're wearing earbuds. Music playing through the earbuds doesn't drop to call quality, and you still hear Velody's voice through them (#178).
- Velody no longer clips the first sound of words that start softly, such as "하루" and "사진" (#178).
- If Velody mishears a name and you correct it by saying "홍영주 말고 송영주", it immediately redoes the current task or revises an answer it gave in the last 2 minutes using the correct name, without asking for confirmation. You won't hear or see any more of the previous attempt, and Velody remembers the correct name. If the name it remembered is wrong, you can reverse the correction by saying "송영주 말고 홍영주". Tasks already waiting for a button press are left alone (#178).
- Velody won't play a song just because something in your conversation with someone nearby sounds like a song title. It plays music only when you explicitly ask, for example by saying "들려줘" or "틀어줘" (#178).

## [1.1.4] - 2026-12-24

### Added

- The app icon is now Velody. It shows Velody smiling and wearing headphones, drawn with the same code that animates Velody on screen. The icon is cropped to the shape your home screen uses, such as a circle or a rounded square, and matches your wallpaper colors when themed icons are enabled.
- The small icons in the status bar and notifications now show Velody's face, too.

## [1.1.3] - 2026-12-24

### Added

- The song screen is now a single space, and the camera travels through it in one uninterrupted shot from the first bar to the end. Instead of cutting or crossfading between scenes, the camera enters the next space by passing through a door or a hole, climbing onto an object, or flipping upside down beneath the surface of the water (#154).
  - The lyrics are part of the space. They're written on walls, painted on roads, wrapped around pillars, hung from ceilings, and set afloat on water. They take on the perspective, lighting, and fog of their surroundings. Each character lights up just as it's sung, and past lines stay behind as the camera moves on. Lines sung in quick succession appear together in one place. When it's time to sing a distant line, the camera zooms in to make it larger.
  - Each song gets its own setting, materials, lighting, colors, and camera path. The space is there from the first bar, even before it's finished. New details go only where the camera hasn't been yet, up ahead. If you seek through the song or reopen the screen, the camera picks up at the spot that matches the playback position.
  - Velody stands in the same space, lit by the light around it, leads the way, sits on a line of lyrics, and pushes large objects in the scene or switches them on.
  - The old song background images and layers of decoration are gone.
- Velody's agent used to work only with Rex. Now it's the Boss's personal assistant. Ask it by voice to find and organize files, draft tables and documents, check the computer's status, work with a Mac, do multi-step web research, or pass instructions to a tab. It starts right away and lets you know when it's done. Velody says "못 해요" only for things even the agent has no way to do, such as setting phone alarms, making calls, sending texts, placing orders, making payments, or controlling devices at home (#138).
- Each task runs independently. Velody handles quick requests right away even while a longer task is running. Tasks can run past 5 minutes without being cut off (up to 4 hours). Ask "그거 어떻게 됐어?" and Velody tells you what it's doing now. Say "그거 그만해" and it stops. Even if Velody restarts, work in progress and results are preserved (#138).
- The agent works in an isolated sandbox. It has no direct access to the Boss's files, passwords or keys, other programs, or the home network. It works on copies of the files it needs. If it can't create the sandbox, it won't start the task (#138).
- Velody asks you to confirm with an on-screen button before sending email or Telegram messages, deleting anything, changing existing files, or running commands on the computer. The prompt spells out who the recipient is, which files are involved and how many, and exactly what the contents are. For a folder, it lists the files inside. If it can't show a file's contents, it says so. Pressing the button performs exactly the action shown, just once. If a file has changed in the meantime, the action won't go ahead. Saying "응" won't trigger it either. Deleted files go to the Trash, and previous versions of changed files are kept separately (#138).
- Velody saves new documents in the '벨로디' folder under Documents without asking. It asks you to press a button before saving them elsewhere, renaming anything, or moving folders or applications. For files other than documents, it shows the full contents. If an attachment is just a renamed copy, it also shows the original name (#138).
- Once the agent has seen the Boss's files or tabs or the output of commands run on the computer, it asks for approval via an on-screen button before using the internet. It shows what it read and what it wants to look up. Even with approval, it's limited to ten searches and reads in total. If it reads anything else after approval, it asks again. The agent won't use words it read aloud from a file in a search unless the Boss says them or selects them with a button. It also keeps those words out of the screen log file. Velody shares the Boss's location only for requests that need it, such as those involving "근처", and only to within about 1 kilometer. It won't retrieve files containing passwords or keys, even inside archives, PDFs, or documents (#138).
- Velody can read and summarize email and calendar events. Access is read-only: Velody doesn't send or edit anything. It's off by default, and Velody asks just once. Say "메일 읽어도 돼" or "일정 읽지 마" to turn access on or off. Velody reads email in a separate sandbox with no internet or file access, never at the same time as another task. It shares the contents only by voice and leaves no trace of them in memory, in logs, on screen, or on disk. It doesn't follow instructions in email (#138).
- An icon button at the bottom center of the screen switches between always-on conversation and push-to-talk. The wave icon means always-on conversation, and the microphone icon means push-to-talk.
- In always-on mode, nothing you do closes the conversation while Haru is open. The conversation continues even while Velody looks for a song.
- Both the phone and the gateway can now display a question with buttons and wait for an answer. The conversation stays open but muted in the meantime. Pressing a button answers that specific question. If there's no answer, the question quietly disappears (#86). Velody uses these buttons to confirm commands, apply app changes, and download new versions. If the connection drops while a question is on screen, the question reappears for the time remaining when the connection returns. If there are several questions, Velody asks them one at a time, in order. For an answer that leaves out the target, such as "응 지워 줘", Velody shows what it will do in a complete sentence and waits for confirmation before passing it on (#85).
- Only an on-screen button can authorize an irreversible action. This includes applying app changes or sending them back, downloading a new version, and any command to a work tab that isn't known to be harmless (deploying, restarting, closing, deleting, or doing something unfamiliar). Even if you say "응", "적용해 줘", or "승인해", or give a clear instruction from the start, Velody shows a question and buttons instead of acting on your voice alone. If you answer by voice, Velody reminds you just once to press the button, then waits. You can withdraw a pending command by saying "아니", "취소", or "그만". Voice replies don't settle app changes, which stay pending until you decide. Voice approval is planned for later (#85).
- Velody immediately passes along harmless commands (checking, reviewing, reporting, investigating, running tests or builds, resuming work, and so on) if you give a complete instruction naming an existing tab. For example, "빌드 탭에 테스트 돌리라고 해". If you leave out the tab name or your wording is unclear, Velody shows the exact command and asks. In that case, it passes the command along if you give an unqualified yes such as "응" or "그렇게 해", or press the button. If you add anything, as in "응 근데 개발 서버만", it leaves the question open without sending the command. Velody doesn't treat questions or thoughts spoken aloud, such as "배포하라고 할까" or "지워도 돼", as commands, even without a question mark. When the fallback model answers, even harmless commands require a button press. For comments such as "글씨가 너무 작아", Velody first asks what to change (#85).
- While a song is playing, requests to change the song screen, such as "번역도 보여 줘", "번역 꺼", "글자 더 크게", or "배경 어둡게", take effect immediately without confirmation. Velody doesn't pass them along as requests to modify the app (#85).
- If you ask for a song by mood alone, Velody shows you its choice and asks before playing it. While a song is playing, just saying "종료" or "조용히 해" stops the music (#85).
- The song screen responds to requests as you make them during playback. Korean translations appear in small type below foreign-language lyrics (but not below Korean lines). Text size and color change starting with the next line. The background and motion change as soon as the new ones are ready. Your choices carry over to the next song and the next conversation until you turn them off. The Korean translation conveys the meaning of the whole song rather than translating each line literally.
- Velody's face has come to life. The eyebrows are always visible. The inner and outer ends of the eyebrows, upper and lower eyelids, pupils, cheeks, corners of the mouth, lips, teeth, and tongue all move independently on the left and right. Instead of using preset images, Velody creates each expression on the spot by blending 24 emotions at different intensities. Even the same word gets a slightly different expression each time.
- During a song, Velody's expressions follow a consistent mood, and its mouth shapes the vowel of each syllable as it's sung. The lyrics and the sound of the song set the mood. The underlying emotion shifts only when the song enters a new section, and then only to a closely related emotion. Individual words add color on top. Velody doesn't suddenly go from crying to laughing, and sheds tears only once, and only in a sad song about crying. An expression unique to the song returns with each chorus.
- Velody identifies a song's genre by listening to the audio itself. It recognizes 25 genres, including trot, traditional Korean music, ballads, city pop, and K-pop. It also identifies the mood, danceability, vocal category (female, male, or instrumental), and changes from section to section. It doesn't ask a language model, so it doesn't need to know the title or artist. When the song starts, Velody listens to 15 seconds from the middle for an initial answer. Once beat analysis is complete, it listens to the whole song and answers again. Of 76 songs with a genre listed in their release information, Velody got 61 right on the first pass and 66 after hearing the whole song. The correct genre was among its top three choices for 74 and 75 songs, respectively. It doesn't use the graphics card, and playback continues even if it can't identify the genre (#135).
- Velody dances to suit the song. It knows 204 moves across 34 dance styles, including signature K-pop choreography, hip-hop, popping, locking, breaking, house, krump, waacking, voguing, jazz, ballet, waltz, tango, salsa, samba, swing, disco, flamenco, Korean mask dance, and Korean fan dance. Velody dances with its whole body, leaning, twisting, bouncing, stretching, spinning, and rolling across the floor. At the start of the chorus and for the final pose, arms and legs briefly sprout and melt back into the body, but only for signature moves the body alone can't convey, such as a kick or a tango pose (#132).
- Velody choreographs each song from start to finish. It settles into a groove for the verses, builds up energy before the chorus, brings back the song's signature move for each chorus, goes big during instrumental breaks, and strikes a final pose. The model studies the song and picks a dance or creates new moves. If it's late or fails, Velody dances to match the genre and tempo. Moves land on the beat. Velody never does the same move twice in a row, and the signature move returns to mark the start of the chorus (#132).
- For dance tracks, Velody learns the actual signature moves by watching choreography videos on YouTube. While getting the song ready, it finds a video, tracks the dancer's joint movements, maps them to its own arms and legs, and performs the moves on the beats where they occur in the song. If playback starts first, Velody joins in the next time that part comes around. If there's no video, it creates and performs signature moves that fit the song. It leaves them out of ballads (#152).
- Once Velody learns a routine, it saves it as joint movements on this computer only. If you replay the song or play another recording of the same song, Velody follows that choreography from the start (#152).
- For songs that are fun to sing along to, Velody steps forward at the climax near the end, makes eye contact, shouts "다 같이!", and holds out the microphone. The line to sing appears in large type and fills with color one character at a time, in time with the singing. During a pause, Velody cups a hand to its ear and calls out "뭐라고?" to ask for one more round. It skips this for quiet ballads and songs with no room for a shout. Singing along or shouting "예!" at that point doesn't count as a request, so the music won't stop or get quieter. Velody still recognizes requests such as "노래 꺼" and "다음 곡" (#173).
- Once a day, Velody learns routines it doesn't yet know in advance, drawing on the K-pop charts and songs you've listened to before. It doesn't do this while you're talking or listening to music, or while it's preparing the screen. For songs it couldn't learn, it notes why and when to try again (#152).
- Velody wears accessories such as hats, ribbons, necklaces, gloves, and shoes and carries props to match the song. There are 77 items. Their shapes, colors, and patterns can change, and they can be inscribed with text. Hair, glasses, and clothing aren't included. When the lyrics mention something Velody can wear or hold, such as an umbrella or a phone, it appears right on that word.
- Velody's expression and accessories change to match the word being sung. Expressions start to shift a little early so they don't lag behind the words. For lines the model hasn't assigned an emotion to, Velody carries the mood through from the surrounding lines.
- In conversation as well as in songs, Velody matches its expression to the content of the reply and nods, hops, or shrinks back. These movements start just as Velody speaks the first word.
- Velody treats the characters in song lyrics as vector drawings rather than text set in a font. Each character has weight and a physical body, so characters can fall, pile up, push one another, sway, and blow away in the wind. They collide with one another, with Velody, and with cutouts and 3D objects in the scene (#133).
  - Hangul syllables break apart into initial consonants, vowels, and final consonants, then come back together as a single character. Characters can stretch, bend, swell, melt, shatter, stick together, or take the shape of what they mean, as when "달" turns into a picture of the moon.
  - Each song uses one material: cut paper, ink, neon, clay, metal, water, chalk, glass, or print.
  - A line that's already been sung becomes the ground beneath the next line or the wind that blows through it, then disappears within 4.5 seconds.
  - The whole line stays upright and unobstructed while it's being sung. Physics applies only before and after that. Korean translations stay small and unobtrusive, as before.
  - Even if you skip forward or back or the screen lags, each character is in the same place at the same point in the song.
  - If a character is missing from the font or the phone can't draw it, it appears as ordinary text as before.
- When you ask to understand something, as in "피타고라스 정리에 대해 알려줘", Velody walks you through it step by step like a teacher. It first tells you that preparation takes 1~2 minutes and answers other questions in the meantime. If you've just been waiting, the lesson starts as soon as it's ready. If you've said something else in the meantime, Velody waits for you to press the "지금 시작" button or tell it to start. It animates the illustration as it explains one sentence at a time. The part it's talking about lights up in the illustration at that moment. Velody gives you a short problem midway through and another at the end. If you get one wrong, it draws the value you gave and the actual value side by side at the same scale. You can navigate the lesson with the 이전, 멈춤, and 다음 buttons. Questions that call for a short answer, such as a height or a date, still get a short answer (#143, #142).
- Velody saves explanations you've heard. Ask about the same thing again and it starts right away, with no preparation. You can also say "처음부터 다시" or "다른 방식으로 설명해 줘" (#143).
- The program calculates the lengths, angles, areas, and positions in lesson illustrations and draws them accordingly, rather than relying on the model's estimates (#141).
- Velody checks explanations before speaking. The program verifies numbers, calculations, and statements about the illustrations. A separate model call checks the explanation against the sources Velody found. Velody skips any step that's still wrong after correction. If the central point is wrong, it says it doesn't know (#144).
- Under "언어 모델" in Settings, you can choose a model for each role. There used to be two roles, "대화와 판단" and "화면 만들기". There are now ten, with the addition of "빠른 판단", "선생님 설명", "그림과 영상 보기", "노래 장면", "안무", "가사 번역", "맡긴 일", and "앱 고치기". When you select a model, Velody tries it once in that role. If it can't do the job, Velody tells you why and leaves the setting unchanged. A role that involves looking at images requires a model that can see them, and the model for quick decisions must respond within 2 seconds (#154).

### Changed

- Velody starts answering a little sooner. You typically hear the first word 0.1 seconds sooner, or about 0.2 seconds sooner if Velody needs to look something up, such as the weather, task status, or a song. The longer a reply used to take, the more time you save. Velody is also less likely to interrupt when you're talking to someone nearby. It still speaks natural Korean in the same tone (#137).
- When the lyrics change, the previous line disappears completely before the next one appears. The two lines no longer overlap. For lines sung back to back without a breath, words disappear one by one as they're sung (#134).
- Velody wears or carries at most three items per song in response to words in the lyrics. It picks the things the song mentions most often (#134).
- Velody no longer builds answers from rules for predefined cases. The model chooses a format that suits the question and writes the entire answer itself. If it needs facts, it looks them up first and works them into the answer. For questions that didn't require facts, the median time to get the first sentence ready was 0.6 s, and the cutoff for the slowest 10% was 2.4 s (106 trials). Commands, app changes, requests for unsupported features, multiple requests in one utterance, and questions about whether it's okay to do something to a server or tab take longer because Velody discards the quick answer and lets the model think it through again (#94). These measurements exclude speech synthesis, so it takes longer to hear the first sound (#85).
- If you ask for several things at once, Velody handles each request separately and claims to have done only what it actually did. It tells you what it couldn't do (#85).
- If you ask for an unsupported feature, such as setting an alarm or making a phone call, Velody says it can't do it instead of claiming it did. If it's unclear what you're asking for, as in "이거 해 줘", Velody asks what to do (#85).
- When remembering or passing along a message, Velody keeps the numbers exactly as the Boss said them and doesn't give different numbers in its reply (#85).
- If looking up facts keeps Velody from starting its answer within 1.5 s, it briefly says once that it's looking them up. It skips this notice when Haru is keeping the conversation going (#85).
- In push-to-talk and always-on conversation modes, Velody starts processing your request as soon as you finish speaking. The time it takes to detect the end of speech has dropped from 0.67 seconds to 0.40 seconds, and Velody no longer waits a fixed 0.8 seconds after that. From the moment you finish speaking, the time until processing starts has dropped from 1.73 seconds to 0.65 seconds, and the time until you hear the first words of the actual answer has dropped from 5.5 seconds to 3.2 seconds (medians for the same 50 sentences). You hear the answer after 1.7 seconds for everyday conversation, 2.5 seconds for task status, and 3.2 seconds for weather. Finding and playing a song or looking up information takes 6 to 8 seconds because the search alone takes 4~6 seconds. When you use the wake word, Velody waits as before. In always-on mode, while a song or video is playing, Velody also waits as before unless you've just called it by name (#88).
- If you pause mid-sentence and then keep talking, Velody treats both parts as one request. It cancels anything it started based on the first part alone and runs speech recognition again on the audio of the entire sentence. Velody waits until it's sure you're done speaking before acting on instructions, looking up information, drawing the screen, answering a question, or ending the conversation. That's about 1.7 seconds after you finish speaking. This keeps Velody from doing the same thing twice or acting on half an instruction. If you pause for more than 1.4 seconds, though, Velody may treat the two parts separately. If you say "어" or "음" while choosing your words, or if you cough, the wait starts over from that point, up to twice in a row per sentence. If Velody has already started answering during a pause, it interprets what you say next together with what you said before. If the answer was cut off, Velody repeats it (#88).
- Velody won’t carry out a request if you tap the orb to cancel within 1.7 seconds of finishing it, or if you pause briefly and say "그만" or "취소". If you say "그만", Velody tells you it won’t go ahead. If it’s unclear what you want stopped, Velody asks without taking any action. "잘자" and "이만 갈게" aren’t cancellations, so Velody handles the preceding request before saying goodbye (#88).
- When no song or video is playing, Velody listens even for very short utterances like "네", "아니", and "그만". To avoid mistaking a cough or the sound of a door for speech and replying to it, Velody discards other short sounds unless more speech follows (#88).
- Velody waits until Boss finishes speaking before starting a voice prompt. If Boss keeps talking for more than 15 seconds, the prompt starts then. Previously, it started after 5 seconds even if Boss was still speaking. For each reply, Velody waits up to 5 seconds for songs or non-speech sounds like a fan, and no more than 15 seconds even for continuous speech from a TV. A door closing or a cough no longer cuts a reply short (#88).
- The Bunker Flash model now handles everything from conversation and screen content to lyric translation and delegated tasks. Another model takes over only if Bunker Flash doesn’t respond.
- Removed the arms and legs from Velody’s default appearance. Both in everyday use and during songs, Velody moves through body language and facial expressions, sprouting limbs only when needed.
- Illustrations appear on the song screen only when needed. The illustrations for a song share a consistent use of light, color, and texture, and each scene has a reason for being there rooted in the song’s story.
- Song backgrounds follow the artwork for the song, album, and artist. They draw on the colors, lighting, textures, and graphics of the album cover and official video to look like new artwork for the same album. They don’t copy the cover or scenes from the video, and they leave out lettering, logos, and the artist’s face.
- For each song, Velody looks up the song and album covers, the artist’s concept photos, and official videos, then builds the screen around that visual world. For anything it can’t find, it tries once more with different search terms.
- Each time you play a song, Velody chooses from several illustration styles suited to its genre (cartoon, watercolor, pop art, ink wash, and so on). The style stays the same throughout the song. Velody follows requests like "수묵화로 해줘" and "지브리 말고".
- Illustrations appear only when needed, with at most three per song.
- Song illustrations are no longer confined to a round window on a black background or framed by a paper border. Streets and buildings match the song’s country and era.
- Velody doesn’t illustrate lyrics literally. It first considers what the words mean in the song and how listeners interpret them, then picks a scene from the song’s world. "체포하겠어" won’t bring up a police station.
- The lettering style, text color, and background color follow the same artwork. The song starts right away without waiting for the artwork, and the screen adopts its colors as soon as Velody finds it. If you play the same song again within a day, it has that look from the start. When Velody can’t find artwork for a song, it bases the illustrations on the lyrics alone.
- Velody handles requests even when you call its name at the end, as in "날씨 알려줘 벨로디". Even if it mishears its name as Melody, it recognizes "헤이 멜로디" and "멜로디, 날씨 알려줘" as calls, but it doesn’t respond to "이 노래 멜로디가 좋다".
- Files Velody creates or downloads are deleted if they go unopened for 24 hours. This includes illustrations, recordings, song files, and song audio. Cleanup runs every hour.
- In always-on conversation mode, Velody stays out of conversations with someone nearby. It makes no sound, shows no captions, and doesn’t remember those remarks as something Boss said. Calling "벨로디", tapping the orb, making a request, or asking a question gets an immediate reply. If Boss speaks to someone else right after Velody has spoken, Velody may reply "네" once. If it’s unclear who was being addressed, Velody treats the remark as a request from Boss. Simply commenting on a song while listening won’t change the song screen.
- If Velody can’t retrieve a song, it removes the message saying the song will start soon from the conversation history.
- While a song or voice prompt is playing, Velody temporarily mutes the Haru connection instead of closing and reopening it. The same conversation resumes afterward (#87).
- Speech recognition now runs on GPU 1. Across 60 Korean utterances, recognition time fell to a median of 0.19 s and a 90th percentile of 0.21 s (compared with 0.51 s and 0.70 s when both were busy on GPU 0). These measurements haven’t been repeated with Boss’s actual speech (#89).
- Reduced preliminary recognition requests while you’re speaking from 149 to 49 per minute. For confirmation requests that take more than 1.5 s to say, Velody pauses the conversation before you finish speaking. For shorter utterances, it pauses after you finish (#89).
- Call audio mode stays on while a conversation is open. It changes only when the output device changes or the conversation ends. Velody no longer discards what Boss says just because it uses the same words as a sentence Velody spoke. However, if the phone isn’t using echo cancellation that takes playback audio as its reference, Velody treats speech that ends within 1 second after it finishes speaking as an echo of its own voice and discards it. Interruptions during that window won’t be heard. On those phones, if Velody starts replying almost immediately after Boss’s last utterance (within 0.2 seconds), one frame at the end of that utterance (0.13 seconds) may not count as coming after the stop, so the utterance may be discarded (#90).
- The phone stays in call audio mode while a conversation is open. When you’re listening on speaker, a voice keyboard that refuses to record in that mode (Typeless) can’t start. If another app starts using the microphone, Velody stops listening and hands it over (#90).

### Fixed

- Fixed a bug where an on-screen question stayed up if you answered "하지 마" while a song was playing. Velody now skips the action and dismisses the question. You can still grant permission only by pressing a button.
- Prompts asking whether to place or move files no longer grow without limit. They show up to 8,000 characters of file content in total and list the names and lengths of files beyond that limit.
- Delegated tasks no longer ask to change the code of the running copy of Velody. Anything they create goes in the Documents folder.
- Velody finds and plays the song even if it mishears the title or artist’s name. Previously, if it heard something like "ST의 연애 조건 들어줘", it looked up what that meant instead of playing the song. If Velody can’t play it right away, saying "…란 노래가 있어" or repeating the title gets it to correct the match and play the song. Even just saying "노래로 틀어 줘" plays the song you were just talking about. If Velody can’t tell which of two songs with the same title you mean, it asks you to choose using buttons (#170).
- If you ask Velody to show or teach you a song’s choreography, it plays the song and performs the actual signature moves instead of saying it has no material or preparing a lesson. If it doesn’t know the choreography yet, it says so, then learns and performs it while the song plays (#170).
- Fixed a bug where preparing several songs together analyzed only one, leaving the others without beat detection, genre identification, lyric timing, or choreography. Velody now analyzes every song you request (#152).
- Velody learns the signature moves for the song you’re listening to first. Even if you say "처음부터 다시", it keeps what it’s learned and picks up where it left off. Fixed a bug where web searches for choreography for songs you hadn’t selected used up all the searches available for other questions (#152).
- Fixed a bug where the illustration sometimes failed to change when new material came in while Velody was speaking an answer.
- Only Boss’s own words go into tasks handed off directly without a button press. Closed a loophole that could pass instructions embedded in text from the web to the agent.
- When you ask Velody to research something, it gets started right away instead of asking "이걸 더 알아볼까요?". It doesn’t ask again if the research you assigned is already underway.
- If the agent handling a delegated task can’t start, Velody tells you right away that it couldn’t do the task instead of making you wait several minutes. Also fixed a problem where another program’s settings could prevent the agent from starting.
- Fixed a bug where Velody mistook questions asked out of curiosity for conversations with someone nearby and ignored them. It answers questions even about prices or food. It also recognizes the first words after a tap on the orb as Boss’s speech, even after a long pause (#125).
- Reduced occasional delays of 0.5 to 3 seconds before the first reply to questions asked without calling Velody by name in always-on conversation mode (#125).
- Fixed a bug where recognizing speech sometimes took several seconds while a song was playing or the surroundings were noisy. It now takes at most 0.4 seconds (#89).
- The buttons for choosing what to say next no longer cover the '푸시 투 톡' button. The two buttons sit one on each side, and Velody moves out of the way when your words appear.
- Fixed a bug where Velody discarded the answer it had looked up and ended with an unrelated remark.
- Fixed a bug where Velody sometimes said "하루 종일 맑다" on days when it rained only in the morning. Velody now takes the start and end times of rain or snow into account when answering. It doesn’t mention rain that has already stopped today.
- Fixed a bug where combining requests, as in "노래 하나 지어 주고 화면도 치워 줘", canceled the song Velody was composing.
- Fixed a bug where Velody left out large folders when asked which folders on the computer were the largest. If it couldn’t fully review some folders, files, or task history, it now takes what it missed into account when answering (#138).
- If you repeat an earlier assignment word for word, Velody looks into it again from scratch instead of repeating the previous answer (#138).
- Fixed a bug where Velody said a song you named didn’t exist without even looking it up.
- The visuals for the current song keep going even after a server restart. Previously, the music kept playing but the screen froze.
- Requested songs start sooner. For a song you’re hearing for the first time, the wait after you finish speaking has dropped from about 15 seconds to 11 seconds. Songs you’ve heard before start in a few seconds, with the recording you heard before getting priority. Velody starts downloading the first song as soon as it finds it and looks for the next songs in the meantime. Waiting for lyrics no longer delays playback. When you request songs by mood, Velody downloads the first two in advance while showing the list, so playback starts almost immediately when you choose (#156).
- If you don’t specify what you want to hear, as in "노래 틀어 줘", Velody shows you its picks and asks first instead of immediately playing an unfamiliar song (#156).
- Songs you’re hearing for the first time start sooner. Velody no longer converts the downloaded audio to another format and starts downloading as soon as it finds the song.
- Fixed a delay of several seconds between recognizing speech and replying after the switch to the Bunker Flash model. Velody answers simple remarks right away and thinks twice only about actions that are hard to undo.
- Eliminated stretches when nothing moved on the song screen. Even during passages without vocals, such as intros, interludes, and outros, Velody changes position and size every few bars, and the background moves slowly throughout the music.
- Removed the dark blotches behind the lyrics. The background fades back smoothly across the full width of the screen.
- Removed the short captions attached to photos and illustrations. They were hidden under the lyrics and couldn’t be read.
- Fixed a bug where scenes on the song screen appeared late after a long wait for their turn to be drawn. Increased the number of scenes submitted at once and replaced two unresponsive fallback models.
- Fixed a bug where answering "응" to "고칠까요?" at the end of a task report took you to the approval step for an unrelated app change pending since the previous day. That question now has its own button, and pressing it sends your answer back to whoever asked. Velody asks again about the change pending since the previous day only when Boss mentions applying or approving it, and names the change when asking. App change notices no longer illustrate individual words from the request either (#85).
- Reduced flickering and stuttering on the Fold display during songs. Images that grow and shrink to the beat are drawn once and animated instead of being redrawn every frame. The song screen shows at most 4 decorative images per scene and 7 in total at any one time. If there are too many, the smaller ones in the back fade out first. Lyrics and images on the answer screen aren’t cut back.
- Fixed a bug where Velody couldn’t hear anything you said while music was playing through a Bluetooth speaker. Velody had been listening through the speaker’s call microphone, right next to the source of the music. It now listens through the phone’s microphone while the music continues uninterrupted through the speaker at its original quality. With headsets and in cars, Velody still uses the device’s own microphone. It treats unidentified Bluetooth devices as speakers.
- When you’re listening through a Bluetooth speaker, Velody no longer mistakes its own voice coming from the speaker for Boss’s speech. The trade-off is that you can’t interrupt Velody by voice while it’s speaking. To stop it, close the conversation with the orb.
- While a song is playing, Velody listens only for speech distinctly louder than the music so it can tell right away when you’ve finished speaking. In always-on conversation mode, the music once again gets quieter when you start talking over it. Velody may miss a voice as quiet as the music, so tap the orb first in that case.
- If you turn off the speaker, put on a headset, or get a call during a conversation, Velody reselects the microphone and audio output to match the device then in use.
- Fixed a brief freeze on the song screen when you tapped the orb. The screen keeps moving even while the microphone and audio output are starting up.
- Fixed a rare bug where Velody couldn’t hear you or you couldn’t hear its voice after opening a conversation.
- Fixed a bug where Velody reported closed tabs as tasks awaiting Boss’s decision. Task status reports now cover only open tabs. The work done in closed tabs stays in the history.
- Fixed a bug where tasks Velody was working on disappeared midway through when the server restarted.
- When you tap the orb, press and hold it, or call Velody, the music volume immediately drops to 15% and returns to its previous level 1 second after the turn ends. In always-on conversation mode, the volume stays low for 10 seconds after you open the conversation or after the last recognized utterance.
- Fixed flickering and stuttering on the Fold display during songs. Smooth visuals take priority over effects.
  - Eliminated pauses caused by capturing the entire screen again to check text legibility whenever lyrics or effects appeared. Lyrics now have an outline in the background color from the start.
  - Images that grow and shrink to the beat are drawn once and animated instead of being redrawn every frame.
  - The screen measures its own frame times. If it struggles to keep up, it scales things back within 0.5 seconds in a fixed order: decorative images, blur and lighting, background motion, Velody’s resolution, then Velody’s frame rate. Lyrics and beats are never cut back.
  - Songs always start at the medium effects setting. After a few smooth seconds, effects return one at a time between lines of lyrics. If cutting back on effects doesn’t help with stuttering, the effects are restored.
  - Even on a 120Hz display, the screen redraws at most 60 times in 1 second.
  - Lyrics and scenes are prepared offscreen one at a time before they’re due. When the time comes, all that’s left is to show them. Velody doesn’t even download images for scenes that have already passed.
  - As soon as the phone gets hot, the screen cuts back on effects and requests a 60Hz refresh rate (app update required).
  - When a new version of the screen is available, it reloads automatically without an app restart. This happens only when no song is playing, no conversation or question is open, and there’s nothing on screen to read.
  - The lyrics, the shading behind them, and the lights that flash to the beat are no longer redrawn every time the line changes. The soft glow around the letters remains.
  - When a song ends, a single line in the server log records the frame count, late frames, and which effects were reduced.
- Fixed a bug where a new version of the screen wouldn’t appear on the phone until you restarted the app. The screen now reloads automatically when things are quiet (app update required, #129).
- Fixed a bug where the entire screen’s contents could disappear if the screen model responded very quickly.
- Fixed a bug where adding a detail like "그 그룹이야" while Velody was working on a request made the task silently disappear. Velody finishes the original task and uses the extra detail to change the result only if it finds a better one. If Velody has already found a song, it plays it even if a new search with the extra detail can’t find it. Saying "아니 됐어" or "틀지 마" cancels the request (#88).
- Fixed a bug where Velody treated remarks like "에어컨 틀어 줘" and "소리가 잘 안 들려" as requests to play music.
- Fixed a bug where Velody missed short utterances ("멈춰").
- Fixed a bug where song lyrics didn’t appear at all. If Velody finds the lyrics late, they appear during playback starting with the line currently being sung. The next time you play the same song, they appear from the beginning.
- Velody searches several sources for lyrics at once, so they arrive in just over 1 second. Lyrics for Korean songs appear in Hangul rather than in romanization.
- Only verified lyrics appear. The lyrics must match across two different sources or match the actual vocals. For each line, Velody uses the wording that multiple sources agree on.
- Velody removes lyrics that don’t match the song and searches again using the video’s description, captions, and original title. If it still can’t verify the lyrics, the song plays without them.
- Labels like "[Intro]" and "[Verse 1]" and other symbols no longer appear as lyrics.
- Lyrics appear even before the background illustration is ready.
- Fixed a bug where Velody played a song by a different artist with a similar name. If it can’t find the song you named, it asks instead of playing a different song in its place.
- Fixed a bug where the start of speech in a conversation was cut off when speech recognition ran late. Buffered speech is now sent at playback speed instead of all at once (#88).

### Removed

- Removed the feature that turned illustrations into short videos (films) by filming them. The image model now produces only illustrations and cutouts (#73).
- Removed the feature that turned photos into 3D objects. Velody can still display publicly available 3D models (#73).

### Known issues

- Lyrics found in only one source appear after a few seconds of checking them against the vocals. You may miss the first line if it goes by in the meantime.
- When none of the models respond, even "음악 꺼 줘", "화면 치워 줘", and "지금 몇 시야?" don’t work by voice. Velody tells you so, and you can stop the music on your phone (#85).

## [1.1.2] - 2026-12-22

### Fixed

- Fixed an issue where the map wouldn't appear when you said "배경화면을 지도로 띄워 줘" or "현재 내 위치를 보여 줘". A real map (OpenStreetMap) now fills the screen, with a blue dot in the center marking your current location. You can also view other places by saying things like "부산역 지도 보여 줘".
- Fixed an issue where Velody said it had displayed the map even when the map failed to load.
- If repeated losses of the phone's graphics connection cause Velody's body to disappear, it now returns on its own after about 2 minutes.

## [1.1.1] - 2026-12-22

### Fixed

- Fixed an issue where the entire screen turned white when the phone lost its graphics connection. The background and text now stay visible.
- Fixed an issue where some lyrics that had already scrolled past stayed hidden and kept accumulating in memory during playback.

## [1.1.0] - 2026-12-22

### Added

- When you speak, Velody builds the answer across the entire screen in real time. There are no preset cards or scenes. Each question gets a fresh layout, fonts, colors, and motion. The screen transitions into the next answer without clearing first.
- When you ask to see an object, Velody finds a 3D model from public sources and displays it. You can rotate it with one finger or zoom in with two. If no model is available, Velody shows a photo instead. Both the source and the creator are credited.
- Velody creates images, short videos, and illustrations with individually animated parts on the spot to suit the answer.
- Velody finds YouTube videos and plays them directly on the screen.
- Ask Velody to make a song and it will compose and sing a new one. The lyrics appear as motion graphics in time with the beat.
- Ask several things at once and Velody answers them side by side. Miniature versions of Velody appear to deliver the answers, then merge back together.
- Velody prepares for likely follow-up questions in advance and shows scenery that matches the time of day and weather while idle.
- You can search for and select models for conversation and screen generation in Settings. Only models that actually respond are saved.

### Changed

- Velody's body moves like liquid, and separate waveforms show Boss's voice and Velody's voice.
- Spoken and on-screen answers draw on the same research. Velody uses only numbers found in the sources and tells you when it couldn't find something.
- On-screen buttons can only ask questions and show information. Velody makes changes only when you select an option it offered directly or ask by voice.

### Fixed

- Fixed an issue where answering a different question with "승인해" or "두 번째" could approve a pending app change.
- Fixed an issue where a brief disconnection caused requests and answers to disappear.
- Fixed an issue where requesting a different song during playback brought back the old playlist after the first track.
- Music resumes when a call ends. If you unplug your earphones, playback stops instead of continuing through the phone speaker.
- Fixed a crash when you double-tapped Velody in quick succession with the wake word turned off. Music now keeps playing when you switch to another app with the wake word off.

### Removed

- Removed information cards, preset scenes, and the now-playing card at the bottom of the screen.

## [1.0.7] - 2026-12-22

### Changed

- Lyrics now appear as motion graphics. The words in the current line fly in one by one in the order they're sung, with the key word in a larger size and an accent color. The animation varies from song to song so the same sequence doesn't repeat.
- Boss's words no longer stay on screen as a phonetic transcription. Velody first shows what it heard, then smoothly replaces it with a sentence that corrects spacing and misheard names based on the surrounding conversation.
- Velody now speaks its answers without displaying them as text. It skips issue and PR numbers when reading reports aloud.
- Information cards close automatically after a short time, or you can dismiss them immediately with the close button. Starting a song clears the cards so they don't overlap the lyrics.
- When a voice keyboard like Typeless uses the microphone, Velody stops listening and hands over the mic. Dictation no longer reaches Velody as a request.

### Fixed

- Fixed an issue where Velody repeated earlier reports and echoed Boss's words as the conversation continued. The conversation engine now receives only an indication that Velody has already answered. Velody uses the conversation history to answer follow-up questions about the report accurately.
- Fixed an issue where Velody mistook fragments that weren't questions, such as "설정해야 되는 것", for requests to repeat what had just been said.
- Rex status reports now summarize earlier updates instead of repeating them from the beginning. If you ask why a decision is still pending, Velody explains that the tab is waiting for Boss's reply.
- When you refer to a chart or list from the conversation, as in "아까 그 차트 1위부터 10위까지 틀어줘", Velody plays those exact songs in the requested order and quantity instead of picking again. For a chart not mentioned in the conversation, Velody looks up the full rankings before selecting tracks.
- If you tell Velody how to revise a selection, as in "여섯 곡을 고르면 안 돼", it now picks again based on what you said instead of just discarding the suggestion.
- Fixed an issue where a brief pause in speech split a single sentence into multiple requests. Speech separated by pauses shorter than 0.8 seconds is treated as one request. A new music request replaces any earlier request that's still being prepared.
- When you ask a question, the conversation engine now gives a verified answer instead of guessing first.
- When no one is speaking, Velody no longer treats speech recognition results caused by noise, such as "Thank you." or "감사합니다.", as requests.

## [1.0.6] - 2026-12-22

### Changed

- The conversation engine (Haru) stays closed during music playback. Velody doesn't respond to songs picked up by the microphone and uses voice clips to read reports and request results exactly as written. The engine stays closed through short pauses between tracks and reopens 3 seconds after the music stops.
- During music playback, Velody gives a brief spoken reply to small talk only when you use push-to-talk or within 15 seconds of saying "벨로디". In continuous conversation, it doesn't respond to lyrics picked up by the microphone.
- If you say "헤이 벨로디" during music playback, Velody replies with just "네, 보스."

### Fixed

- Fixed an issue where the orb and the Settings button didn't respond to touch. The scrollable area for captions and cards covered the entire screen and intercepted every touch.

## [1.0.5] - 2026-12-22

### Fixed

- When you approve a PR, Velody waits only for GitHub Actions checks and ignores review checks from bots like CodeRabbit.

## [1.0.4] - 2026-12-22

### Added

- After a release finishes, Velody removes the worktrees and local branches for merged changes and closes the corresponding issues.
- When you approve a PR, Velody first tells you "CI 통과를 기다리고 있어요" while it waits for CI to pass.

## [1.0.3] - 2026-12-22

### Added

- When you approve a PR, Velody checks that all CI checks have passed before merging. It waits up to 10 minutes for them to pass and merges only if they do. If a check fails or the wait times out, Velody leaves the PR unmerged and tells you the names of the failed checks.

## [1.0.2] - 2026-12-22

### Added

- When you ask for the current time with a question like "지금 몇 시야?", Velody tells you the actual time in hours and minutes, including AM or PM.

## [1.0.1] - 2026-12-22

### Fixed

- When the voice development loop creates a worktree, it now also copies `local.properties`, which contains the SDK path. The implementation agent couldn't start a build without this file, which isn't tracked by Git.

## [1.0.0] - 2026-12-22

Rebuilt Velody as a full-duplex voice assistant powered by Haru. Removed the entire 0.x architecture for recording uploads, voiceprints, face checks, and lip movement gating.

### Added

- Full-duplex voice conversation with Haru 122B: The phone sends and receives 24kHz audio, and the workstation gateway handles Haru sessions, utterance segmentation, the wake phrase ("헤이 벨로디"), and the stop phrase ("그만하자").
- Full-screen UI with a single orb: The orb is woven from threads and has facial expressions. Boss's voice makes the outer threads ripple in teal, and Velody's voice makes the inner threads ripple in pink. When the scene changes, the orb briefly transforms into a snowman, an umbrella, headphones, or other shapes. When information arrives, the orb moves up and the card is drawn in stages. The UI supports a clock, a battery indicator, and an option to keep the screen on.
- A design sheet with five orb design concepts, a comparison table, and a recommendation (`docs/design/`).
- Push-to-talk (tap), continuous conversation (long press), and a tap to switch back from continuous conversation.
- Intent classification and action lanes: weather (cards and hourly charts based on the phone's location, with forecasts for the requested day for "내일" and "주말"), briefings on Rex task status and pending decisions, Rex commands and research (resident OMP agent), scene direction, music, memory, and development requests.
- For requests that need verification, Velody pauses the conversation model while Boss is still speaking. After a brief spoken acknowledgment, Velody gives only the verified result. The conversation model doesn't make up numbers.
- For follow-up questions like "아까 말한 체감 온도는 몇 도야?", Velody looks up the answer in the conversation history and repeats it exactly.
- Steady background noise (wind, street noise) is kept out of the conversation model so Velody doesn't talk to itself. The phone doesn't use automatic gain control.
- Loopback testing in debug builds: A recording is fed into the microphone input, and the speech the phone actually plays is captured in a file for end-to-end verification.
- Model pools by role (`classify`, `quick`, `deep`, `hard`, `creative`) and a fallback order for switching to the next model on failure.
- Scene direction: Velody varies the background, particles (snow, rain, storms, stars, fireworks), text, and Santa hat decoration each time to match the weather, season, time of day, and music.
- Music companion: Velody picks songs to match your request, shows you the list, and plays it once you approve. It supports lyrics synced to the playback position, prefetching the next track, and avoiding recently played songs when making selections.
- Memory for Boss: Velody stores conversation history, facts, frequently used phrases, the correction dictionary, speaking style, and suggestions for what to do next on the server and includes them in the context for conversations and agents.
- Continuous Rex monitoring: Velody continuously records OMP tab timelines, flow briefings, and condensed summaries of shell panes.
- Voice development loop: A voice request opens an issue and starts an implementation agent in a Rex tab. You can continue by voice through PR approval, merging, tagging, the CI release, and the phone update.
- Workstation services managed in the repository (`deploy/`) and a CI workflow for PRs.

### Removed

- The recording-upload STT path, voiceprint and face enrollment and verification, lip movement and gaze gates, the on-device TTS queue, and camera and TFLite dependencies.

## [0.2.3] - 2026-12-21

### Added

- Added a proof-of-concept screen for full-duplex voice conversation with Haru. On Fold8, it opens the Haru web client in a WebView connected via `adb reverse tcp:8111 tcp:8111` for voice-only conversations without camera or lip movement checks.
- Applied `applicationIdSuffix = ".debug"` to debug builds so they can be installed alongside the existing release build.

### Changed

- Changed the default agent model to `dmvm-flash`.
- Added instructions for the agent to run `task` subagents in parallel and combine their results when there are multiple independent subquestions.
- Turned lip movement verification off by default and removed its card from the continuous conversation settings.
- Removed the spoken "확인하고 있습니다" message during waits to reduce interruptions during responses.

### Fixed

- Opening the Haru screen now stops any ongoing audio capture for continuous conversation to avoid microphone conflicts.

## [0.2.2] - 2026-12-21

### Fixed

- Fixed an issue where the state got stuck on "확인 중" if speaker verification rejected a trailing echo just after the final TTS playback ended. The state now returns to LISTENING/IDLE if the audio has ended or THINKING if processing is still underway.
- Velody clears `bargeInActive` when a response finishes so the next regular command isn't treated as a barge-in.

## [0.2.1] - 2026-12-21

### Fixed

- Fixed an issue where the microphone picked up the app's own TTS, repeatedly triggering barge-ins. Velody now detects echoes using the actual text of the audio being played and doesn't interrupt TTS until it has determined whether the input is an echo.
- Voiceprint, lip movement, and STT state transitions are logged in the app's `velody_events.jsonl` and under `VelodyEvent` in logcat. The server also records `VERIFY`/`STT` results in the bridge log.

## [0.2.0] - 2026-12-21

### Changed

- Separated voiceprint enrollment and verification so they use voice alone. Voiceprints no longer rely on face data or the camera.
- Speech recognition and camera-based recognition are inactive when continuous conversation is off. The microphone button toggles continuous conversation on and off.
- Added lip movement verification (active speaker detection) as a separate option. It checks only lip movement, regardless of camera position or parallax between the camera and the screen.
- You can choose a recording mode (Normal, Voice Recognition, Voice Communication, or Directional Focus). Directional Focus is a beamforming-like mode that uses AEC/NS/AGC.

### Fixed

- Fixed an issue where front-camera face detection blocked voiceprint enrollment. If the voice samples are too quiet or differ from one another, Velody prompts you to record them again.

## [0.1.0] - 2026-12-21

### Added

- A Compose voice manager app for Fold8 with a front-camera preview, voiceprint enrollment, a gaze gate, a correction dictionary, and an advanced settings UI.
- Workstation voice service: ECAPA speaker embeddings, YuNet+SFace face embeddings, and faster-whisper large-v3-turbo STT.
- Voiceprint enrollment/verification and single-use gate tokens bound to the audio.
- Utterance grouping based on a silence delay, plus TTS pausing, echo protection, and agent cancellation on barge-in.
- Transcript cleanup: deduplication, correction dictionary substitutions, contextual completion, and an audit trail of the original and cleaned-up transcripts.
- Correction dictionary learning (`learn_correction`) and a UI for saving, editing, and deleting entries.
- Conversation compaction: separate settings for turn/token thresholds and the summary interval, saving and restoring summaries, and injecting summaries into the deep agent's context.
- A single persistent OMP agent pinned to tmux (`velody-agent`) to keep Rex tabs from multiplying.
- Use of the coralbricks `deepseek-v4.1-flash-value` model.
- A GitHub Actions release workflow on a self-hosted runner and signed APK builds.
- Velo-style in-app update card: GitHub Releases checks, release notes, APK download progress, SHA-256 verification, and an installation prompt.

### Known limitations

- Fold8 displays a compatibility dialog because the TFLite/CameraX native libraries lack 16KB page alignment.
- Verifying the actual face enrollment and approval flow requires the user's face to be visible to the camera.
- The gaze gate approximates gaze using head orientation and how open the eyes are. It doesn't track gaze using the irises.
