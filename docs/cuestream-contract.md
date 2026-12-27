# Velody 1.1: who talks to whom

Shared contract for everyone building the generated screen. Read all of it; your own part must fit the others exactly.

## The product in five sentences

Velody is the boss's personal voice assistant on a Galaxy Z Fold8 (cover 475x751 css px portrait-ish, inner 932x704).
The boss speaks; Haru (full-duplex speech model) answers by voice; the whole screen becomes the answer at the same time.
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
GPU 0 holds the generators (about 60 GB free before 3D) and the mind model. GPU 1 belongs to Haru; speech recognition is the only other tenant (about 2.3 GB of 11 GB free, #89).

## Phone page (stage web) <-> native app

The app shows `http://<host>:8122/?app=1&device=<device>&token=<token>` in a full-screen WebView. `app=1` hides the page's
own clock, gear, ask box. Native keeps only: clock and battery, gear and settings, permission notice, update notice, and the
native orb until the page has said `ready` (then a cross-fade; back to the native orb when the page is lost).

Page -> app, by `androidx.webkit` WebMessageListener named `velodyNative`, allowed only for the stage origin and main frame;
each message is a JSON string:

- `{"type":"ready"}` first frame drawn
- `{"type":"tap"}` Velody was tapped, `{"type":"hold"}` Velody was pressed for 450 ms (for apps up to 1.1.6; later ones hear a hold themselves, anywhere on the screen, and take the touch from the page while the microphone is muted)
- `{"type":"say","text":str}` the boss touched something that speaks for him (a follow-up, a choice)
- `{"type":"answer","id":str,"answer":str}` the boss touched a button of the question with that `id`; the app sends it on as `answer`, never as speech
- `{"type":"music","action":"pause"|"resume"|"next"|"stop"}`
- `{"type":"video","playing":bool}` a video with sound started or stopped on the page
- `{"type":"ink","color":"#rrggbb"}` the colour the native clock and gear take on

App -> page, by `window.velody.receive(obj)`:

- `{"type":"voice","state":"idle"|"listening"|"thinking"|"speaking","mode":"idle"|"tap"|"continuous","mic":0..1,"voice":0..1,"micWave":[32],"voiceWave":[32]}` about 30 times a second while anything moves
- `{"type":"heard","text":str,"seq":int}` the boss's words, corrected in place while seq stays the same
- `{"type":"question","id":str,"text":str,"buttons":[{"label":str,"answer":str}]}` a question waits for the boss (#86); the page keeps it above whatever the screen shows until
  `{"type":"question","id":str,"done":true}`. A button's touch is `{"type":"answer",...}` to the app. Until the page is ready the app shows the question itself
- `{"type":"music","id":str,"position":ms,"playing":bool}` about 4 times a second, `"id":""` when no song is loaded; the page interpolates. The app plays all
  music natively; the page never plays a song itself when `app=1`
- `{"type":"link","online":bool}`, `{"type":"visible","on":bool}`
- `window.velody.back()` returns true when the page used the back gesture

A cue may contain `<button data-say="words">...</button>`: touching it says these words for the boss. The model that writes them has read web pages, so such
words only ask and show. What approves, changes or orders something is asked with `session.ask` (below), and only the buttons of that question or, for what is harmless, the boss's
own words decide it. It waits 180 s at most, and its buttons are gone when it ends. When the phone line drops, the question is shown again, without a word, once
the phone is back in time, also when a new line comes before the old one is known to be dead; an app that was restarted comes back idle, and then the question
has ended. One question waits at a time and none replaces another: the next one, and the news of a finished change, wait until it is settled. What cannot be undone is
done by a button only: applying or sending back a change of the app, a new version, and whatever an agent would do that is not known to be harmless. What a job of the boss's own agent wants done outside its box is frozen when it is
proposed, and the question is written from what is frozen (`backend/agent_acts.py`), never by the agent. Its one way is `Actions.by_button`,
which wants the `Pressed` answer of the very question that was shown for it, once; `PhoneSession.on_answer` alone makes a `Pressed`. No words lead there, not "적용해 줘" and not a clear
first order: they bring the question up, or take a waiting order or version back ("아니", "취소"); a change goes on waiting. After words she says once that the button on the screen decides.
Approval by voice is planned for later. When the agent's report ends with an offer
("... 고칠까요?"), that question gets its own buttons and a yes to it goes to the agent, whatever else waits. A change left from an earlier day is asked about again only when he names it.
News about a change of the app is shown without the words of the request: they are no subject to draw. An order of which every act is harmless (look, review, report, find out, run tests or a build, go on; `backend/consent.py`, which knows what is
allowed and not what is dangerous) leaves at once when it is a finished imperative with a tab by a name that exists now. Otherwise it is put to him in his own words, and a plain complete yes
or the button sends it; with anything added to the yes the question stays. When the fallback model answers, which does not think, only buttons decide. An order to look something up needs no tab. While a song plays, a wish about its
screen goes to `StageLink.wish(device, wish, limit)` at once and is no change of the app: the mind chooses among the deeds that the stage has (`wish` below), and what the stage cannot do is said to him. For remembering and playing the mind's reading is enough. A button is
always enough for the thing it was shown for. A finished change (6 h) or a new version (15 min) that he speaks of after its question has ended is put on the screen again.

## Phone <-> gateway (additions to `backend/protocol.py`; `card`, `card_patch`, `scene`, `card_action` are removed)

- phone -> gateway: `{"type":"say","text"}` is handled as if the boss had said it; `{"type":"video","playing":bool}` is
  treated like music playing (the Haru session stays open and muted meanwhile); `{"type":"models"}`; `{"type":"set_model","slot":role id,"id":str}`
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
  (this phone can follow) and `"navigating"`; a phone that still follows a way the gateway does not know is told `on:false`. phone -> gateway `{"type":"navigation","on":false}`:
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
  All he says while he holds is for her. From the release on the phone sends silence, because the Haru session steps with the sound that comes in and has to go on to its answer; the gateway ends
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
  phone -> gateway `{"type":"answer","id":str,"answer":str}` (#86). One question waits at a time; it ends by an answer, by expiry (180 s), by a stop
  phrase, by idle, by a phone drop or by a newer question. An answer that names an ended question, or is not one of its buttons, is dropped.
  Gateway code asks with `await session.ask(text, buttons, ttl_s=180.0) -> str | None`: Haru stays open on the same session, muted; the result is the
  pressed button's `answer`, or what the boss himself said in reply, or `None`. His reply counts once his sentence is over (below), with all of it, and only if he began the sentence, its first piece, after the question was
  posted, it is not a bare call of her name, and no music was playing and no video covered a second of any piece of it or half of his words (then only a button answers:
  the microphone carries the song, not him; the mind reads it as ordinary words, and it decides nothing). Words a page wrote for him never count. A bare
  "그만" drops the question
- When a sentence of his is over (#88). In push-to-talk and an open conversation without music his words are handed over as soon as they are recognised, and a pause may turn out to
  be the middle of the sentence. Until 0.8 s have passed after a recognition without another word (1.07 s where the end of his words is found after 0.40 s: with `aecho`, no music and no video) nothing is
  done for them: no action, no screen (so no look-up by the stage), no answer to a question, no goodbye. What only reads (the weather, his tabs, the search for songs) and her spoken answer may begin, the
  answer not without `aecho`. New code that has an effect waits with `await handover.sentence_over()`. `EffectsTest` runs one answer of every template, and a bare "꺼", "그만" and "멈춰" over a song, and fails when the
  screen, the phone, an agent, the memory, the music, a question, a note for Haru or the saved state is touched before. An effect that only comes with other words, or in the gateway itself, it does not see.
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
  The page's end button is `{"type":"support","do":"nav_stop"}`. The map's streets come through the stage at `/ofm/...` (`stage/basemap.py`, OpenFreeMap), so the page loads nothing foreign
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
