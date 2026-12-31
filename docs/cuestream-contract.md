# Velody 1.1: who talks to whom

Shared contract for everyone building the generated screen. Read all of it; your own part must fit the others exactly.

## The product in five sentences

Velody is the boss's personal voice assistant on a Galaxy Z Fold8 (cover 475x751 css px portrait-ish, inner 932x704).
The boss speaks; Velody answers by voice; the whole screen becomes the answer at the same time.
The screen is written live by Claude Opus 5.6 as a stream of cues (HTML/SVG fragments) and nothing about its look is
preset: the code states physics and intent, the model decides form. The screen is one continuous matter: nothing ever cuts,
everything transforms into what follows. Voice and screen use the same looked-up facts, in short natural Korean, and never
mention ids, file names, issue numbers or tool names.

## Processes on the workstation

| Process | Code | Address |
|---|---|---|
| Gateway (phone voice link, answers, memory) | `backend/voice_gateway.py`, `backend/answer.py`, `backend/actions.py` | `:8121` |
| Stage server (screens) | `backend/stage/director.py` | `:8122` |
| Pictures (ComfyUI, NVFP4 FLUX.2-klein-4B) | `backend/stage/painter.py` is its client | `127.0.0.1:8188` |
| Pictures to living vectors (SAM 3.1) | `tools/stage/vectors/server.py`, `backend/stage/vectors.py` client | `127.0.0.1:8192` |
| A thing in a picture to 3D (a second ComfyUI, Pixal3D, GPU 1) | `backend/stage/solids.py` is its client, `tools/solids/` | `127.0.0.1:8189` |
| Song model (`acemusic` CLI), speech `:18765`, transcription `:8130`, language models `127.0.0.1:10100/v1` | | |

Both servers require the token in `~/.config/velody/gateway.token` (`?token=`). Being on the tailnet is not enough.
Only a device named in `~/.config/velody/trusted-nets` needs none (one address or network per line, `#` for comments; no file, nobody).
`VELODY_TRUSTED_NETS`, comma separated, takes the place of the file, also when it is set to nothing. Both servers read it at startup and do not
start on a line they cannot read or a file that others can write. Its address does not let a web page in: the gateway takes no request with an
`Origin` by it, the stage only one whose `Origin`, if any, is its own `Host`, and that an IP address, not a name.
The stage server asks this machine itself for none as well, as long as it is called
`127.0.0.1` or `localhost`: a tunnel or proxy that ends here brings another name. `/control` opens only from here, and never for a page in a browser.
GPU 0 holds the generators (about 60 GB free before 3D) and the mind model. Speech recognition runs on GPU 1 (about 2.3 GB), where the mind model does not slow it (#89).

## Phone page (stage web) <-> native app

The app shows `http://<host>:8122/?app=1&device=<device>&token=<token>` in a full-screen WebView. `app=1` hides the page's
own clock, gear, ask box. Native keeps only: clock and battery, gear and settings, permission notice, update notice, and the
native orb until the page has said `ready` (then a cross-fade; back to the native orb when the page is lost).

The messages of this line are in `backend/contracts/page-app` (schemas, examples and README). No message is listed here.

A cue may contain `<button data-say="words">...</button>`. Its words may come from a web page. A tap sends `say`, limited to
`TOUCHABLE` in `actions.py`; it is **not** an `answer` to a pending question. The gateway supplies the question and its buttons separately.

### Questions and approvals

`PhoneSession.ask(text, buttons, ttl_s=180.0, by_word=False)` in [`voice_gateway.py`](../backend/voice_gateway.py) displays one question
with a fresh ID. The session is held meanwhile. There are two ways to return a `protocol.Pressed` for that ID:

- **Touch:** `on_answer` requires the current ID and an `answer` from that question's buttons, not a label or an index. A wrong ID,
  an unknown answer or a late duplicate is ignored. A button can also mean **no**.
- **Voice:** `on_user_text` can press **only the first button** of a live question with `by_word` enabled and buttons present.
  The whole microphone reply must pass [`consent.approves_aloud`](../backend/consent.py): a recognized call of her name and only
  `승인`, `승인해` or `승인해줘` after removing the call and normalizing, with no trailing `?`. The usual phrase is “벨로디, 승인”.
  The start of the utterance must be known and at least **1 s after this posting** (`APPROVES_AFTER_S`). Page taps, typed input,
  speech marked `over_sound` and guest mode do not count. If the question or her own words quote the phrase and her voice was
  heard around that start, `approved_aloud` rejects the possible echo. This is not speaker identification.

[`actions.by_word`](../backend/actions.py) opts in only when `question.button` or `question.kind` is set, there are exactly two buttons,
and the first **answer** starts with `"네, "` or equals the answer of `ALLOW`, `APPLY` or `UPDATE`. For example, `메일 보내기` has the
answer `네, 메일 보내기`. A model's own choices, `choose` even with two options, and `돌려보내기` / `그대로 두기` do not qualify.
The gateway adds the phrase and first label to the displayed text when eligible and neither playback nor guests are present at posting.
It checks the reply again; the hint is not permission.

`consent.button_only` and `by_word` answer different questions. Applying or sending back a change, requesting an update and orders not
known to be harmless require proof, not an interpretation of “네”, “적용해 줘” or even the button's answer spoken verbatim.
`Actions.by_button` checks the `Pressed` ID against `shown_as` and its value against the chosen answer, then consumes it **once**.
“벨로디, 승인” can thus select `바로 적용`, never `돌려보내기`. `지금 업데이트` requests the update, not Android's installation confirmation.

### Approval examples

[`DecisionTest.test_approval_examples`](../backend/tests/test_gateway_faults.py) runs the following rows as data. `change`, `unfit` and
`update` use the corresponding `Actions` questions. `Q` stands for the current display ID; speech carries no ID of its own. Korean inputs
are microphone replies starting 1 s after posting, without other sound, guests or echo. Uppercase inputs are button **answers**.
The result is for the individual `PhoneSession.ask`: a named `Pressed`, ordinary `text` (no proof), `ignored` (still waiting) or
`end` (`None`). A zero TTL forces expiry. `new line` is the old session's result when another connection takes over the same device.

<!-- approval-cases -->
| Action | `by_word` | TTL (s) | Link | ID | Input | Result |
|---|---|---|---|---|---|---|
| change | yes | 180 | active | Q | 벨로디, 승인 | APPLY |
| change | yes | 180 | active | Q | 네 | text |
| change | yes | 180 | active | Q | 승인 | text |
| change | yes | 180 | active | Q | “벨로디, 승인”이라고 적혀 있어요 | text |
| change | yes | 180 | active | Q | 전했어요 | text |
| change | yes | 180 | active | Q | SEND_BACK | SEND_BACK |
| unfit | no | 180 | active | Q | 벨로디, 승인 | text |
| unfit | no | 180 | active | Q | SEND_BACK | SEND_BACK |
| update | yes | 180 | active | Q | 벨로디, 승인 | UPDATE |
| update | yes | 180 | active | old | UPDATE | ignored |
| update | yes | 180 | active | Q | APPLY | ignored |
| update | yes | 0 | active | Q | — | end |
| change | yes | 180 | idle | Q | — | end |
| change | yes | 180 | dropped | Q | — | end |
| change | yes | 180 | new line | Q | — | end |

### The display and the pending action

- **One display per session.** A direct second `PhoneSession.ask` replaces the first, ending the old ID without an answer.
  Stop, idle, expiry and loss of the connection also end that display. A closed or idle session cannot post a question.
- **One queue per device.** `Actions.put` / `in_line` serialize questions and news of finished changes. A new queued question does
  **not** replace the one being asked. Follow-ups to its reply go before the rest. A lesson can ask directly; the displaced action
  waits for the floor and can be shown again. A stop or going idle drops the remaining queued questions, not the news.
- **Time to answer.** `Actions._ask` passes the time left, not a new 180 s on every display. For an unread question it initially
  allows an extra 60 s for reading; `_read_out` gives 180 s once read or after two attempts. An explicit spoken re-ask can start a
  fresh window. A press less than 0.7 s after first appearance in `_ask` is treated as meant for the preceding screen and discarded.
- **Reconnection.** If still undecided and in time, `_ask` can post the same action on the device's new active session with a **new ID**,
  even before the old link is known to be dead. The wait for reconnection is capped at the remaining time or 180 s, whichever is less.
  A question already heard is shown silently. An expired display does not return, and an idle return cannot answer it. A later queued
  question has its own turn. `OFFER_TTL_S` (action 180 s, change 6 h, update 15 min) is for remembering offers, not extending a button's
  life. Mentioning a pending change or update after its question ends can bring up a new question, not approve the old one.

Compare `QuestionTest` in `test_voice_gateway.py` (replacement, stale ID), `OrderQuestionTest` in `test_gateway_faults.py` (queue,
drop, return and expiry), and `ButtonsFirstTest`, `LineTest` and `ButtonOnlyTest` in `test_actions.py` (timing, ordering and proof).

### What the decision covers

An order to a tab can leave immediately in the boss's own words when `consent.weigh` recognizes a complete imperative to a named live tab,
every act is known to be harmless and the model's version agrees (e.g. “빌드 탭에 테스트 돌리라고 해”). A lookup needs no tab.
A plain complete yes can answer a harmless order once heard
when `Actions.decide` allows it; it is **not** a `Pressed` and cannot authorize a protected action. If `turn.unsure` is set,
`Actions.own` requires a button for an order or build even when harmless. The same `by_word` test still applies. A request to start
work on the app (`build`) is not approval to apply the result (`change`). A refusal can withdraw an order or an update; it does not
send a change back. A change left from an earlier day is asked about again only when he refers to it. News of a change is shown
without the words of the request.

The [boxed agent](../backend/agent_system_prompt.md) proposes each necessary change once. `agent_acts.freeze` fixes its contents;
`agent_acts.question` and `Actions._outside` decide whether it needs approval. A new ordinary `~/Documents/벨로디/표.xlsx` can be placed
without asking. Placing it in `~/Downloads/`, replacing a document or reusing a path marked for removal requires approval. The agent uses
a new name instead of overwriting unless asked to edit that file. It stops on refusal or no answer, without retrying by another route.
If the outcome is unknown **after** execution was requested, the agent reports that uncertainty. See `ActsTest` in `test_agent_box.py`
and `AgentJobsTest` and `HandOverTest` in `test_agent_jobs.py`.

Mail and calendar changes require approval of the frozen proposal. A `choose` answer (button, number or option as read) only identifies
the choice. An offer at the end of a report (“… 고칠까요?”) has its own question; accepting it goes back to the agent, not to a waiting change.
One matching relay to the named tab (“테스트 돌려 줘”) can satisfy the order. Delivery does not prove consent, execution or success. Product
approval is for the displayed action only: it does not grant a development agent permission to run commands, nor does that permission approve
anything in the app. See `GeneratedAnswers` in `test_consent.py`, `EntrustedTest` in `test_agent_jobs.py` and `PlaceTest` in `test_coordinator.py`.

While a song plays, a wish about its screen goes to `StageLink.wish(device, wish, limit)` at once and is no change of the app: the mind chooses
among the deeds that the stage has (`wish` below), and what the stage cannot do is said to him. For remembering and playing the mind's reading is enough.

## Phone <-> gateway (additions to `backend/protocol.py`; `card`, `card_patch`, `scene`, `card_action` are removed)

- phone -> gateway: `{"type":"say","text"}` passes on a page tap, not a microphone reply or approval; `{"type":"video","playing":bool}` is
  treated like music playing (the session is held meanwhile); `{"type":"models"}`; `{"type":"set_model","slot":role id,"id":str}`
- gateway -> phone: `{"type":"models","items":[{"id","name","provider"}],"roles":[{"id","title","about"}],"current":{role id: model id},"error":str|null}` as the answer to both; the phone shows the roles as they come, and `error` is the Korean reason why a choice was refused
- phone -> gateway: `{"type":"connectors"}` asks how the services stand that she reads for him (#182), also when he comes back to the settings; `{"type":"set_connector","id":str,"name":str,"on":bool}`
  is the switch of one thing read there; `{"type":"connect","id":str}`, `{"type":"disconnect","id":str}`; `{"type":"signed_in","state":str,"code":str?,"error":str?,"error_description":str?}`
  passes on what a sign-in page has sent back, as it came
- gateway -> phone: `{"type":"connectors","items":[{"id","name","by","about","account","state","status","note","trouble","read","reads":[{"id","title","on"}],"connect","disconnect","again","share"}]}`,
  the answer to these, and by itself when he has switched something by voice. The app shows it as it comes and knows no service by its name: `connect`, `disconnect` and `again` are the labels of buttons, `share` a text
  to pass on to an administrator, `""` is none; `state` (`"on"|"off"|"unknown"`) is only a colour. A connect that begins is answered with `{"type":"sign_in","id":str,"url":str}`: an `https` page the app
  opens in the real browser, never in a view of its own. The page leads back to `msauth://io.github.yhzion.velody/<any path>`, which `SignedInActivity` takes
- Only his touch in the settings begins a sign-in or switches something on there: the page cannot send these messages, and the mind has no action for them; his words go through the template `allow`. What proves
  the sign-in stays in the gateway (`backend/microsoft.py`); its `state` counts once, for 15 min, and only from the phone that began. The code is held in memory by a phone whose line is away, and written nowhere;
  tokens never leave the workstation
- Navigation (#349): gateway -> phone `{"type":"navigation","on":bool}`. While on, the phone sends `location` about once a second, with `speed` and `heading` where the fix
  has them, from a foreground service of type location so that it goes on behind another app; the microphone is not opened for it. `hello` carries `"navigation":true`
  (this phone can follow) and `"navigating"`; `location` carries `"car":true` while the phone is connected to a car, and is sent again when that changes; a phone that still follows a way the gateway does not know is told `on:false`. phone -> gateway `{"type":"navigation","on":false}`:
  he has ended it from the notification
- `user_text` carries `"seq"`: a correction of the same words keeps its number, and so does the whole sentence that takes the place of its first half
- `hello` and `set_mode` carry `"aecho": bool`: whether the phone cancels Velody's own voice with its playback reference
  (the call audio mode's echo canceller, fed by her voice track; #90). With it the gateway drops nothing by timing. Without it the gateway drops
  words of the boss whose last voiced frame lies within one second after Velody's own voice was sent, or up to 0.13 s before it, i.e. what was heard
  while she was speaking or just after: her echo, and on such a phone a barge-in too. Words he finished earlier are his. When her voice is heard
  while a segment of his is open and he has stopped, that segment is closed at his own last voiced frame, so her echo cannot be counted as his last
  words; while he is still talking nothing is cut, nor when he barges in over her voice. Known limit: when her echo
  arrives with almost no delay, words that ended 0.13 to 0.2 s before her voice cannot be told from it and are lost. Nothing is ever dropped for sharing words with her
  last sentence
- `set_mode` with the reason `orb_hold` opens a `tap` exchange for as long as he holds the screen of a muted phone, and `{"type":"release"}` says that he has let go: his words are taken as whole.
  All he says while he holds is for her. From the release on the phone sends silence, and the gateway goes on to her answer; it ends
  the exchange after it, or a second after the release when no words were recognised. The reason `mute` turns a continuous conversation into such an exchange without his voice, so an answer under
  way is not cut off; what was said before it is judged as in the conversation. Without a playback reference `orb_hold` also stops her clip, because his voice alone could not, and she says nothing until he lets go
- phone -> gateway `{"type":"aecho","aecho":bool}`: what the phone's conversation audio really has now, sent whenever its audio session starts or ends
  (the echo canceller attached for it, or not). `hello` declares the reference a conversation would have (`aecho` for the FULL capture mode),
  whichever mode the phone is in when it says hello, because the gateway may open the conversation itself (a wake call, a report).
  `"mic"` and `"output"` name the types of the microphone and the output in use (`"builtin_mic"`, `"bt_a2dp"`, never a name or an address); the
  gateway writes them to its log. With a Bluetooth loudspeaker the phone stays out of the call audio mode, which would take the music off the
  loudspeaker, and listens with its own microphones: no canceller, so `aecho` is false. In headphones nobody else hears her, so it is true.
  With a loudspeaker the phone sends silence while her voice can sound in the room (up to half a second and the length of its buffer after her last
  sound), so her clips are not cut by their own echo; the rule above catches what still slips through. He cannot barge in by voice there, only by touch.
  In a car (`"car":true`: a hands-free device that is not worn on the head) the conversation goes through the car's own microphone and loudspeakers, and an
  attached canceller does not keep all of her out. There an utterance that begins while she can be heard and is over within a second after her
  voice was sent is hers and is dropped, unless it is her name, an order, a stop or an answer of one word that she is not saying herself. A sound cuts her
  clip short, so what goes on after that is his; what he says into her answer in less than a second and is none of these is lost.
  While he holds the screen in a car she is silent, as on a phone without the playback reference, and all that is heard is his
  While a song plays there, the phone sends silence for everything that does not stand out from the song: his sentence has an end only then
- gateway -> phone `{"type":"question","id":str,"text":str,"buttons":[{"label":str,"answer":str}]}` and `{"type":"question","id":str,"done":true}`;
  phone -> gateway `{"type":"answer","id":str,"answer":str}` (#86). Clear only the ID named by `done`. See [questions and approvals](#questions-and-approvals)
  for the two sources of `Pressed` and [the display and the pending action](#the-display-and-the-pending-action) for expiry and reconnection.
  An ordinary reply returns text for the caller to interpret. The gateway waits for the whole sentence (below), excludes a bare call of her name,
  a known start before posting and words marked `over_sound` (music or video still playing at capture, or covering at least 1 s or half the voiced
  frames of a piece). Such playback cannot approve; a refusal can still withdraw an order. A bare “그만” drops the question without answering.
- When a sentence of his is over (#88). In push-to-talk and an open conversation without music his words are handed over as soon as they are recognised, and a pause may turn out to
  be the middle of the sentence. Until 0.8 s have passed after a recognition without another word (1.07 s where the end of his words is found after 0.40 s: with `aecho`, no music and no video) nothing is
  done for them: no action, no screen (so no look-up by the stage), no answer to a question, no goodbye. What only reads (the weather, his tabs, the search for songs) and her spoken answer may begin, the
  answer not without `aecho`. New code that has an effect waits with `await handover.sentence_over()`. `EffectsTest` runs one answer of every template, and a bare "꺼", "그만" and "멈춰" over a song, and fails when the
  screen, the phone, an agent, the memory, the music, a question or the saved state is touched before. An effect that only comes with other words, or in the gateway itself, it does not see.
  All that is kept of a sentence (sound, words, request) belongs to one `handover.Sentence` and ends with it, so no sound is acted on twice
  - A sound without words ("음", a cough) begins the wait again, twice at most until he says a word (`THINKS_TIMES`); it is no text of the request
  - He goes on and she has said nothing: the request is taken back, and the whole sentence is one request
  - He goes on and she has begun to answer: his further words are a request of their own that knows what he had said, and how much of the answer he heard. An answer cut off counts as not given
  - He says "그만" or "취소" after a pause (`phrases.CANCELS`): after a whole request it is cancelled and he is told so; after half a one ("돌고 있는 테스트 ... 그만") it is the end
    of the sentence; when `phrases.complete` cannot tell, nothing is done and he is asked. While a question waits, it drops the question as before
  - He says good night after a request: the request is carried out, then the farewell is handled as if said alone
  - What he says while an older order is still being carried out does not end that order when it only adds to it (`Actions.replaces`): "그 그룹이야" after a search for songs. The search made of what he adds
    counts when it finds something; else what the order has found does. "아니 됐어", "틀지 마" and the like (`phrases.withdraws`) take the order back
  - He taps to cancel or goes idle: the request is cancelled, and what is still being recognised is dropped. The line drops: a sentence he had finished is still carried out, half of one is not
  - A sound of less than 0.67 s counts only as part of a sentence that is open, or as one of the words in `phrases.ALONE`

## A big screen beside the phone

`/?watch=<device>` shows what the phone of that name shows, for a talk: same cues, same moment, drawn by the big screen itself. It is
never the page that counts, and it makes no sound: voice, songs and videos are the phone's. All it can do is touch a question for him.
It gets nothing of the phone unless he has switched it on there (송출); off the air it is told an empty screen and a touch there is not passed on.

- phone page -> stage: `{"type":"onair","on":bool}` when he presses the switch, and `onair` (with `app`) in its `hello`, so that a server that
  has started anew learns it again. The app's page keeps it while the app lives.
- stage -> big screen: `{"type":"onair"}` when he has just switched it on: the page passes it to the one around it as
  `postMessage({velody:"onair"})`, and the talk turns to the phone.
- stage -> big screen: `{"type":"shape","w":int,"h":int,"dpr":num,"here":bool}` (`here`: on the air, and the phone's page is there) when it
  comes, and whenever the phone is turned, folded or opened, or its page comes or goes; then `moment` (or `clear`, when no answer stands there) with all that is on the screen, so that nothing is
  left of what it showed before its line broke; from then on everything the phone's page gets. The page passes `shape` to the one around it as
  `postMessage({velody:"shape",w,h,here})`, which gives the frame that size.
- stage -> phone page: `{"type":"watched","on":bool}`, again for each big screen that comes. While it is on, the page sends
  `{"type":"show","m":<voice|heard|music>}`, what the app has told it, and the big screen gets it as `{"type":"phone","m":...}`.
- The page around it -> big screen `postMessage({velody:"say",text})` -> stage `{"type":"say","text"}` (120 characters at most) -> phone page
  `{"type":"touched","text"}` -> app `say`. For the gateway that is a button of a page, so it does only what `TOUCHABLE` allows. Nothing else that
  a big screen sends is read: no answer to a waiting question comes from there.
- The page forbids every frame around it (`frame-ancestors 'none'`). Whoever puts it into one serves it himself and allows his own page only.

## Gateway <-> stage server: WebSocket `ws://127.0.0.1:8122/control`, one JSON object per message

gateway -> stage

- `{"type":"show","id":str,"device":str,"ask":str,"data":obj|null,"look_up":bool,"choices":[{"label","say"}],"optional":bool,"location":{lat,lon}|null,"private":bool,"guests":bool}`
  Put this answer on that phone's screen. `look_up`: find the facts yourself. `optional`: draw only if a screen adds something.
  Several `show` close together are answered side by side (child Velodys), not one after the other.
  `private`: it may hold what stands in his files. It is drawn, but not kept as what a later look-up starts from.
  `guests`: other people see it (#177), so the log of his work is not looked at.
- `{"type":"navigation","device":str, ...}` the way he is on (`backend/navigation.py`), one of: `"route":{"line":[[lon,lat]],"to":{"name","lat","lon"},"walk":bool,"length":m,"seconds":s,"steps":[{"at":m,"icon","label","road","point":[lon,lat]}]}`;
  `"at":{"lat","lon","heading","along":m,"left_m","left_s","step":int,"to_step":m}`, about once a second; `"arrived":{"name"}`; `"off":true`. The stage passes it to the phone's page alone
  (`stage/web/nav.js`), gives a page that comes back the route with the last `at`, and takes the way down when the gateway's line is gone; `stage_is_back` draws it again.
  The page's end button is `{"type":"support","do":"nav_stop"}`, its switch between car and feet `{"type":"support","do":"nav_mode","value":"walk"|"drive"}`.
  While on a way and in front, the phone sends the back camera on `ws://…:8122/eyes?device=&token=` (binary: 4 bytes big-endian header length, JSON `{"focal","turn"}`, JPEG; the newest only is
  read). `stage/eyes.py` has `tools/eyes` (127.0.0.1:8132) look at it and tells the page `{"type":"navigation","scene":{objects,lanes}}` or `{"scene":{"away":true}}`. It also has `tools/reality` (127.0.0.1:8133) make the picture into his surroundings in 3D, at most twice a second and no faster than the page takes them: `{"scene":{"surface":{columns,rows,focal,down,height,depth,picture,at}}}` (16-bit centimetres and a JPEG, both base64; `at` is the way's `at` as the frame arrived, and the page places the surroundings there). Nothing of the camera is kept. The map's streets come through the stage at `/ofm/...` (`stage/basemap.py`, OpenFreeMap), so the page loads nothing foreign
- `{"type":"facts","id":str,"data":obj,"private":bool}` more true data for a moment that is already on screen: it transforms, it does not restart
- `{"type":"perform","device":str,"track":Track}` stage this song (native playback starts by itself; the page follows its clock)
- `{"type":"prepare","device":str,"track":Track}` get the next song's performance ready
- `{"type":"wish","id":str,"device":str,"wish":obj}` (#184) what he asks of the screen of a song, any of: `translation` true|false|"usual", `letters` "larger"|"smaller"|"usual", `color` "#rrggbb"|"usual",
  `text` in his words for whoever describes the next scenes, `usual` true for all of it; these hold for the songs that follow. `away` and `back`, lists of "velody" and "letters", hold for this song.
  The answer is `facts` with this `id` and `{"cannot":[str]}`: what of it was not done, and why
- `{"type":"clear","device":str,"anew":bool,"song":bool}` nothing of before is left, nor comes any more what was on its way. `anew`: he has asked for it, and his wishes for the looks of songs are taken back, too.
  `song`: one is playing; its stage is set up anew at the place where it is
- `{"type":"question","device":str,"id":str,"text":str,"buttons":[{"label","answer"}]}` a question that waits for the boss (#86). The stage server keeps it above every screen and
  gives it to a page that comes back, until `{"type":"question","device":str,"id":str,"done":true}`. Its buttons are drawn by the page itself (`#question`), not by the
  screen's model: the question is a property of the pending question, not of any one screen. A touch on one is sent to the gateway as the answer

- `{"type":"show","id":str,"device":str,"ask":str,"lesson":true,"wait":str,"location":...,"kept":key,"before":key}` prepare a lesson on `ask` (#143); `wait` is what she
  has just said about it. The stage looks up the facts, has the lesson written, checks it (#144), puts it away under a key and only then answers with `lesson` below. What he asks
  meanwhile is answered on the same screen. `kept`: give this one again, nothing is written; `before`: he has had this one and wants another way
- `{"type":"begin","id":str}` the lesson takes the whole screen now; answered with `"began":true`
- `{"type":"saying","id":str,"n":int,"from":int,"to":int,"wait":s,"lasts":s}` the characters `from` to `to` of sentence `n` of that lesson sound in `wait` s, for `lasts` s (#142).
  The board moves by this alone. `{"type":"saying","id":str,"done":true}`: nothing more is said, what has been told stands there whole
- `{"type":"speech","id":str,"device":str,"to":str,"occasion":str}` she speaks to people who are there (#177): the screen says to whom, large and calm. No model writes it.
  `{"type":"speech","id":str,"thought":str}`: the one thought they are to remember takes the place of that, unless something else is on the screen by now
- `{"type":"answered","id":str,"n":int,"said":str}` his answer to the question in sentence `n`, "" when he was silent

stage -> gateway

- `{"type":"lesson","id":str, ...}` with one of: `"steps":[{"n","say","ask":[choices]}],"key":str,"title":str,"watched":bool` the lesson is ready; `"began":true` its board is up;
  `"news":"writing"|"checking"|"mending","say":str` how far it is; `"gone":key` a kept one is there no more; `"cannot":str` what she says instead;
  `"failed":str`; `"dropped":true` something else has taken the screen; `"heard":n,"verdict":"right"|"wrong"|"else","steps":[...]` what she says to his answer
- `{"type":"steer","id":str,"do":"back"|"pause"|"next"}` he has touched a button below the board
- `{"type":"facts","id":str,"data":obj,"empty":bool}` what was looked up, so that the voice says the same thing
- `{"type":"song","device":str,"track":Track|null}` Velody's own new song is recorded and ready to be played; `null`: it could not be made
- `{"type":"next","device":str,"asks":[str]}` what is prepared to be answered at once

`Track` is the one in `backend/protocol.py`, plus optional `"path"`: the audio file on the workstation.

## Python modules in `backend/stage/` (flat imports; run as `python3 backend/stage/director.py`)

| Module | Offers |
|---|---|
| `common.py` | paths, port, addresses |
| `models.py` | `complete()`, `stream_model()`, per-provider limits |
| `cues.py` | cue parser, `clean`, `attr`, `outline` |
| `streams.py`, `prompts.py`, `director.py` | streams, prompts, sessions and server |
| `figures.py` | `Figure`: pictures by construction. A model names what is drawn, code works out every coordinate, measures it and `draw`s it (#141) |
| `lesson.py`, `lesson_prompts.py`, `web/lesson.js` | `prepare()` writes and checks a lesson with the model of the role `lesson` in `model_roles.json`, for which nobody stands in; `Lecture` performs it; the page moves the board with her voice |
| `painter.py` | `order_pictures(cue)`, `job(path)` |
| `finder.py` | `solid(name_en, name_ko) -> {"key":"3d-....glb","of","by","license","source"} or None` a ready public 3D model, with poster; `photos(name_en, name_ko, n) -> [{"key","of","source"}]` true photos, best first |
| `lookup.py` | `look_up(ask, model, have) -> data`; `data["materials"]` is a list of `{"key","kind":"photo"|"video"|"solid"|"map","of","source",...}` |
| `maps.py` | `paint(lat, lon, zoom) -> "map-<hash>.webp"` a true map with the place marked in its middle; the stage lays it behind everything |
| `vectors.py` | `trace(key, parts=()) -> svg text or None`, `order_drawings(cue)`, `job(path)` |
| `songs.py`, `song_space.py`, `performance.py`, `analyze.py`, `align.py` | songs and their staging |
| `taste.py`, `palate.py` | `track["taste"]`: genre (keys `GENRES`), mood, dance, voice, by section, as the recording sounds; `genre(track) -> key or None`. The page has it as `media.data.taste` |
| `foresight.py` | `ambient(...)`, `foresee(...)`: what to have ready before the boss asks |

Files in `~/.local/share/velody/stage/materials/<key>` are served as `media/materials/<key>`; a request for a file that is
being made waits for it. In a cue, `<figure data-material="key"></figure>` holds a photo, painted picture, video
(`yt-...`) or 3D thing (`3d-....glb`).

`backend/model_choice.py`: `ROLES` names every part of the work that a language model does, with its default, its stand-ins and what a model
must be able to do. `catalog() -> [{"id","name","provider"}]`, `offered() -> [{"id","title","about"}]`, `current() -> {role: model}`,
`chosen(role)`, `pool(role)` with the stand-ins, `choose(role, id)` after a trial in that role; kept in `~/.config/velody/models.json` and read
anew for every request.

## Testing without wasting anything

- Your own stage server: `CUE_PORT=<your port> python3 backend/stage/director.py`. Never use 8121, 8122, 8188-8191, 8791.
- Work on mechanics with replayed recordings (`~/.local/share/velody/stage/recordings/*.jsonl`, `/?replay=...` or
  `window.__stage.handle(msg)`) or with `CUE_MODEL=datamaker/bunker-flash`, which is free and unlimited. Use
  `anthropic/claude-opus-5-6` only to judge final quality, a few times.
- Browser on this VM: Playwright at `/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright`, browser
  `/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome`, flags `--use-angle=gl-egl
  --ignore-gpu-blocklist --enable-gpu-rasterization` (without them there is no real GPU). `tools/stage/*.mjs` are examples.
- Look at your screenshots with the `read` tool. A passing script is not a good-looking screen.
