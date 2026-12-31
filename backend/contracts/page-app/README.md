# page-app

The page-app line is the JSON exchanged between the stage page and the native app inside its full-screen WebView. The page sends by `window.velodyNative`; the app sends back by evaluating JavaScript in the page. The app is the older side (`lines.json`: `older: app`).

## The line

- Who opens it: the app loads the stage page in a WebView and registers the `velodyNative` message listener for the stage origin only, on the main frame (`app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:300` (`StageView`)). The page's `tell` uses optional chaining (`backend/stage/web/stage.js:37` (`tell`)), so in a plain browser, with no native listener, its messages go nowhere.
- Order: the page sends `ready` after its first frame is drawn (`backend/stage/web/stage.js:3376` (`wish`)). On `ready` the app starts the feed and calls `window.velody.standby()` (`app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:154` (`show`), `app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:169` (`show`)). Afterwards the feed tells `visible` always and the other kinds only while the page is visible (`app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt:165` (`next`)).
- When it breaks: the app's `parse` returns `null` for an unknown `type` and on any exception, so the handler is not called (`app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt:117` (`parse`)). The page's `receive` has no branch for other types. The app's `tell` ignores the result of evaluating JavaScript except for `back`.

## The messages

| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `heard` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`heard`) | `backend/stage/web/stage.js` (`receive`) |
| `heat` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`heatScript`) | `backend/stage/web/stage.js` (`receive`) |
| `link` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`next`) | `backend/stage/web/stage.js` (`receive`) |
| `music` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`music`) | `backend/stage/web/stage.js` (`receive`) |
| `playlist` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`listing`) | `backend/stage/web/stage.js` (`receive`) |
| `postcard` | app-to-page | nobody in this tree | `backend/stage/web/stage.js` (`receive`) |
| `question` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`question`) | `backend/stage/web/stage.js` (`receive`) |
| `visible` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`next`) | `backend/stage/web/stage.js` (`receive`) |
| `voice` | app-to-page | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`voice`) | `backend/stage/web/stage.js` (`receive`) |
| `answer` | page-to-app | `backend/stage/web/stage.js` (`box`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `broadcast` | page-to-app | `backend/stage/web/stage.js` (`showOnAir`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `browsing` | page-to-app | `backend/stage/web/player.js` (`browse`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `hold` | page-to-app | `backend/stage/web/stage.js` (`her`) | nobody in this tree |
| `ink` | page-to-app | `backend/stage/web/stage.js` (`setPalette`), `backend/stage/web/stage.js` (`wish`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `music` | page-to-app | `backend/stage/web/player.js` (`constructor`), `backend/stage/web/stage.js` (`lift`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `onair` | page-to-app | `backend/stage/web/stage.js` (`showOnAir`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `ready` | page-to-app | `backend/stage/web/stage.js` (`wish`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `say` | page-to-app | `backend/stage/web/stage.js` (`root`), `backend/stage/web/stage.js` (`showAsk`), `backend/stage/web/stage.js` (`takeIn`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `selectTrack` | page-to-app | `backend/stage/web/player.js` (`constructor`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `sing` | page-to-app | `backend/stage/web/stage.js` (`loop`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `standby` | page-to-app | `backend/stage/web/stage.js` (`reportStandby`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `tap` | page-to-app | `backend/stage/web/stage.js` (`lift`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |
| `video` | page-to-app | `backend/stage/web/stage.js` (`sound`) | `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` (`parse`) |

## What one end has and the other has not

These are stated, not repaired.

- `hold`: the page sends it when Velody is pressed for 450 ms (`backend/stage/web/stage.js:2734` (`her`)). The app's `parse` has no `hold` case and falls to `else -> null` (`app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt:134` (`parse`)), so it is dropped.
- `postcard`: no sender in this tree sends it. The page's `receive` reads it: when `minutes` differs from the stored value it stores the new one and calls `greet()` (`backend/stage/web/stage.js:3192` (`receive`)).
- `postcard.minutes`: read by the page as above, never sent by any sender in this tree. The valid example carries it because `receive` compares it; a `postcard` without it does not compare a number.
- `voice.mode`: the app sends it in every `voice` message (`app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt:198` (`voice`)). The page's `receive` takes `mic`, `voice` and `state` and passes the whole message to `base.voice` (`backend/stage/web/stage.js:3173` (`receive`), `backend/stage/web/velody.js:1017` (`voice`)), and the readers of the stored message use `state`, `mic`, `voice` and the waves, never `mode` (`backend/stage/web/velody.js:1274` (`hear`)).

## What the app calls on the page

- `receive(m)`: the app passes one message or an array of them to `window.velody.receive` (`app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt:177` (`next`)), and the thermal status the same way (`app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt:143` (`heatScript`)). The page handles `voice`, `heard`, `question`, `music`, `playlist`, `visible`, `postcard`, `heat` and `link`; other types reach no branch (`backend/stage/web/stage.js:3173` (`receive`)). The feed starts only after `ready`, so an older page that lacks `receive` is never fed.
- `back()`: the app evaluates `window.velody.back()` and runs its fallback when the result is not `"true"` (`app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:101` (`back`)). The page returns `true` when it went back, closed the sheet or rested, and `false` when it is resting with nothing behind it (`backend/stage/web/stage.js:3206` (`back`)). A page without `back` returns no `"true"`, so the fallback runs.
- `broadcast(on)`: the app calls it with optional chaining, only when ready and after a `broadcast` message has set its state (`app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:106` (`broadcastTo`)). The page acts only when native controls are in use and `on` is a boolean, then switches on air (`backend/stage/web/stage.js:3167` (`broadcast`)). A page without it is a no-op.
- `dimControls(hidden)`: the app calls it with optional chaining, only when ready (`app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:111` (`dimControls`)). The page acts only when native controls are in use. It dims when `hidden` is `true` and the page is at rest, or when a song is loaded and `song` is reported (`backend/stage/web/stage.js` (`shade`)): then its controls and its music player go, and the player takes no touch. A touch that brings the controls back presses nothing that was hidden and sends no `pause` or `resume`; what stayed on the screen, such as the pills and an active cast sign, takes it as usual (`backend/stage/web/stage.js` (`pointerdown`)). A page without it is a no-op.
- `standby()`: the app calls it with optional chaining right after `ready` (`app/src/main/java/io/github/yhzion/velody/ui/StageView.kt:169` (`show`)). The page returns unless it runs in the app, is not a watch page and has the native listener; then it takes over the controls and reports standby (`backend/stage/web/stage.js:3159` (`standby`)). A page without it sends no `standby` message.
- `hold` is not a call on the page: it is a page-to-app message, dropped as above.

## Acceptance rows N01, N02, N03

- N01: `hold` is sent by the page and read by no current app, and is named in this README.
- N02: `docs/cuestream-contract.md` points to `backend/contracts/page-app`, and its section on the phone page and the native app lists no message.
- N03: this README names `receive`, `back`, `broadcast`, `dimControls`, `standby` and `hold`, and cites `app/src/main/java/io/github/yhzion/velody/ui/StageView.kt` and `backend/stage/web/stage.js`.

## Examples

Valid examples show what the code sends today, with made-up values. A refused example is its valid one with one change, and the name says the change.
