# Velody for Android

벨로디(Velody)는 Galaxy Z Fold8에서 동작하는 음성 비서입니다. 보스(사용자)를 대신해 Rex 세션을 관리하고, 음악을 틀고, 날씨와 작업 현황을 카드로 보여 주며, 대화할수록 보스를 더 잘 알게 됩니다. 화면에는 오브 하나만 있고, 대화는 워크스테이션의 Haru 전이중 음성 모델이 맡습니다.

## 구조

```mermaid
flowchart LR
  phone[Fold8 앱\n오브 UI · 전이중 오디오] -- WebSocket 8121\nPCM 24kHz + JSON --> gw[voice_gateway.py]
  gw -- realtime --> haru[Haru 122B\n전이중 음성]
  gw -- 발화 단위 --> stt[velody-stt\nfaster-whisper]
  gw --> router[router.py\n의도 분류]
  router --> actions[actions.py\nRex · 날씨 · 음악 · 장면 · 개발]
  actions --> roles[roles.py\n역할별 모델 풀]
  actions --> agent[agent_tmux.py\n상주 OMP 에이전트]
  actions --> devloop[dev_loop.py\n이슈 → PR → 릴리즈]
  gw --> memory[memory.py\n보스 기억]
  observer[rex_observer.py\nRex 탭 상시 관찰] --> actions
  phone -- HTTP 8120 --> bridge[server.py\n상태 · 음악 파일]
```

- 폰은 오디오 입출력과 화면만 맡습니다. 음성 인식, 의도 분류, 작업 실행, 기억은 모두 워크스테이션에서 처리하고 저장합니다.
- Haru가 대화를 이어 가는 동안 행동 레인이 따로 일을 처리합니다. 확인된 사실(날씨 수치, 곡 목록, 세션 상태)은 같은 목소리의 TTS로 정확히 읽어 줍니다.

## 디자인

오브 UI의 다섯 가지 컨셉과 비교표, 추천안은 [디자인 시트](docs/design/velody-orb-design-sheet.html)에 있습니다. 브라우저에서 바로 열리는 한 파일짜리 오프라인 문서이고, 각 컨셉이 애니메이션으로 재생됩니다. 평가 점수는 `docs/design/orb-concept-scores.json`, 추천 근거는 `docs/design/orb-recommendation.md`에 있습니다.

## 사용법

| 입력 | 동작 |
|---|---|
| 오브 탭 | 한 번 묻고 답하는 푸시투톡 |
| 오브 길게 누르기 | 연속 대화 |
| 연속 대화 중 오브 탭 | 푸시투톡으로 복귀 |
| "헤이 벨로디" | 대기 중에도 연속 대화 시작 (설정에서 끌 수 있음) |
| "그만하자", "이따 다시 부를게" | 연속 대화 종료 |
| 카드 좌우 스와이프 | 카드 닫기 |
| 설정(톱니바퀴) | 서버 주소·토큰, 호출어, 화면 켜짐 유지, 시계, 앱 업데이트 |

예시 요청:

- "오늘 날씨 어때?": 폰 위치로 날씨 카드와 시간별 차트를 그리고, 비·눈·폭풍 장면을 연출합니다.
- "신나는 겨울 노래 틀어줘": 곡을 골라 목록을 보여 주고, "응 틀어줘"라고 하면 재생합니다. 가사는 재생 위치에 맞춰 움직이고 다음 곡은 미리 받아 둡니다.
- "지금 내가 결정해야 하는 거 있어?": Rex 탭 관찰 기록에서 결정 대기 항목과 진행 상황을 브리핑합니다.
- "벨로디 설정에 OO 기능 추가해 줘": 이슈를 열고 Rex 탭에서 구현 에이전트를 실행합니다. PR이 준비되면 승인을 묻고, 승인하면 병합·태그·릴리즈 후 폰 업데이트까지 이어 갑니다.
- "기타가 아니라 깃허브야": 잘못 알아들은 단어를 교정 사전에 저장해 다음부터 바로잡습니다.

## 백엔드 모듈

| 파일 | 역할 |
|---|---|
| `backend/protocol.py` | 폰과 게이트웨이 사이의 메시지·카드·장면 규격 |
| `backend/voice_gateway.py` | 폰 연결, VAD, 호출어·종료어, Haru 세션, 정확한 음성 보고 |
| `backend/haru_realtime.py` | Haru 전이중 실시간 클라이언트 |
| `backend/router.py`, `backend/phrases.py` | 규칙 우선 의도 분류, 애매하면 `classify` 역할 모델 |
| `backend/roles.py`, `backend/model_roles.json` | 역할별 모델 풀과 대체 순서 |
| `backend/actions.py` | 의도별 실행: 날씨, 장면, 음악, Rex 상태·명령, 조사, 기억, 개발 |
| `backend/memory.py` | 대화 기록, 사실, 자주 쓰는 말, 교정 사전, 말투, 제안 (SQLite) |
| `backend/rex_observer.py`, `backend/context_monitor.py` | Rex 탭 타임라인과 셸 패널 압축 문서 |
| `backend/dev_loop.py` | 음성 개발 루프: 이슈, 작업 트리, 구현 에이전트, PR, 병합, 릴리즈 |
| `backend/agent_tmux.py` | tmux 상주 OMP 에이전트 (홈: `~/.local/share/velody/agent-home`) |
| `backend/weather.py`, `backend/music.py`, `backend/scenes.py` | 날씨, 곡 검색·가사, 장면 연출 |
| `backend/server.py` | 상태 확인, Rex 세션 요약, 음악 파일 범위 요청 (`/health`, `/sessions`, `/media/<id>`) |
| `backend/voice_service.py` | faster-whisper 전사 (`/transcribe`) |
| `backend/phone_sim.py` | 폰 없이 게이트웨이를 시험하는 시뮬레이터와 입력 주입 도구 |

## 모델 역할

`backend/model_roles.json`에서 역할마다 모델과 추론 강도, 시간 제한을 정합니다. 앞 모델이 실패하거나 빈 답을 주면 다음 모델로 넘어갑니다.

| 역할 | 용도 | 기본 순서 |
|---|---|---|
| `classify` | 규칙으로 못 가른 의도 분류 | `local/dmvm-flash` |
| `quick` | 브리핑 요약, 곡 선정, 기억 정리 | `local/dmvm-flash` → `datamaker/bunker-flash` |
| `deep` | 깊은 조사 | `datamaker/bunker-flash` → `coralbricks/deepseek-v4.1-flash-value` |
| `hard` | 어려운 판단 | `anthropic/claude-sonnet-5-5` → `datamaker/bunker-flash` |
| `creative` | 장면 문구와 연출 | `local/dmvm-flash` → `datamaker/bunker-flash` |

## 기억과 성장

- 모든 대화는 `~/.local/share/velody/memory.db`에 저장합니다. 몇 턴마다 `quick` 역할이 사실, 말투, 다음 제안을 뽑아 정리합니다.
- 교정 사전은 다음 전사부터 바로 적용됩니다.
- Haru 세션을 열 때 보스에 대한 요약과 최근 대화를 함께 넣어 문맥이 이어집니다.
- 상주 OMP 에이전트는 고정된 홈 디렉터리에서 실행되므로 OMP의 기억·스킬 기능이 그 디렉터리에 쌓입니다.

## 워크스테이션 서비스

```bash
deploy/install-services.sh          # 설치·갱신·재시작
systemctl --user status velody-gateway velody-bridge velody-stt
journalctl --user -u velody-gateway -f
```

| 서비스 | 주소 | 내용 |
|---|---|---|
| `velody-gateway.service` | `0.0.0.0:8121` | 폰 음성 연결 (`/v1/voice?token=…`), 로컬 입력 주입 (`/v1/operator`) |
| `velody-bridge.service` | `0.0.0.0:8120` | 상태, Rex 세션 요약, 음악 파일 |
| `velody-stt.service` | `127.0.0.1:8130` | faster-whisper 전사 |
| `haru-122b.service` | `127.0.0.1:8110` | Haru 전이중 음성 모델 (저장소 밖에서 관리) |
| `tts-serve.service` | `127.0.0.1:18765` | 보고용 TTS (저장소 밖에서 관리) |

게이트웨이 토큰은 `~/.config/velody/gateway.token`에 있습니다. 폰에는 설정 화면에서 넣거나 다음처럼 넘깁니다.

```bash
adb shell am start -n io.github.yhzion.velody/.MainActivity \
  --es host 100.97.34.29 --es token "$(cat ~/.config/velody/gateway.token)"
```

폰 없이 시험하기:

```bash
cd backend
python3 phone_sim.py --mode tap --say question.wav --listen 15   # 24kHz 16-bit mono WAV
python3 phone_sim.py --inject "오늘 날씨 어때?"                   # 연결된 폰 세션에 말한 것처럼 입력
```

디버그 빌드에서는 폰 안의 오디오 경로까지 시험할 수 있습니다. 녹음 파일을 마이크 입력으로 넣고, 폰의 음성 트랙이 재생하는 내용을 파일로 받습니다(재생은 무음 처리).

```bash
P=io.github.yhzion.velody.debug
adb shell run-as $P mkdir -p files
adb shell "run-as $P sh -c 'cat > files/in.wav'" < question.wav
adb shell am start -S -n $P/io.github.yhzion.velody.LoopbackActivity \
  --es host HOST --es token TOKEN --es mic_file in.wav --es play_out out.pcm --es mode tap
adb shell "run-as $P cat files/out.pcm" > out.pcm                  # 24kHz 16-bit mono
```

`--es mode`는 `tap`, `continuous`, `idle`(호출어 대기) 중 하나입니다.

## 버전 규칙

[Semantic Versioning 2.0.0](https://semver.org/)을 따릅니다.

- `MAJOR.MINOR.PATCH`를 `gradle.properties`의 `VELODY_VERSION_NAME`에 둡니다.
- 릴리즈 태그는 `vMAJOR.MINOR.PATCH`이며, CI가 태그와 버전이 일치하는지 검증합니다.
- 변경 요약은 `CHANGELOG.md`에 남깁니다.

현재 버전: `1.0.0`

## 빌드와 테스트

```bash
./gradlew :app:testDebugUnitTest :app:assembleDebug
(cd backend && python3 -m unittest discover -s tests)
```

디버그 빌드는 `io.github.yhzion.velody.debug`로 설치되어 정식 빌드와 나란히 쓸 수 있습니다.

## 정식 릴리즈 (CI)

릴리즈는 GitHub Actions의 셀프호스티드 러너에서 빌드합니다.

1. `gradle.properties`의 `VELODY_VERSION_NAME`, `VELODY_VERSION_CODE`를 올립니다.
2. `CHANGELOG.md`에 변경 요약을 추가합니다.
3. 커밋 후 태그를 만들고 밀어 올립니다.

```bash
git tag -a v1.0.0 -m "Velody v1.0.0"
git push origin v1.0.0
```

- `.github/workflows/ci.yml`: PR과 `main` 푸시마다 백엔드·안드로이드 단위 테스트와 디버그 빌드를 실행합니다.
- `.github/workflows/release.yml`: 태그 검증, 단위 테스트, 서명 APK 빌드와 서명 검증, `velody-update.json` 생성, GitHub Release 업로드를 수행합니다.

앱은 `velody-update.json`으로 새 버전을 확인하고, SHA-256을 검증한 뒤 설치 화면을 엽니다. 음성 개발 루프가 릴리즈를 마치면 "지금 폰에 업데이트할까요?"라고 묻고, 승인하면 같은 경로로 설치합니다.

필요한 저장소 시크릿:

| 이름 | 내용 |
|---|---|
| `VELODY_KEYSTORE_BASE64` | 릴리즈 `.jks` 파일의 base64 |
| `VELODY_KEYSTORE_PASSWORD` | 키스토어 비밀번호 |
| `VELODY_KEY_ALIAS` | 키 별칭 (예: `velody`) |
| `VELODY_KEY_PASSWORD` | 키 비밀번호 |

키스토어와 비밀번호는 저장소에 커밋하지 않습니다.

## 셀프호스티드 러너

이 워크스테이션의 러너 라벨은 `velody`입니다. 워크플로는 `[self-hosted, linux, x64, velody]`에서 실행됩니다.

```bash
gh api repos/yhzion/velody-android/actions/runners --jq '.runners[] | "\(.name) \(.status)"'
systemctl --user status actions-runner-velody.service
```

## 알려진 제한

- 대기 중 호출어 인식은 마이크를 계속 쓰므로 배터리를 소모합니다. 필요 없으면 설정에서 호출어를 끕니다.
- 화자를 가리지 않습니다. 연속 대화 중에는 주변 사람의 말도 들릴 수 있습니다. 일정한 잡음은 폰과 게이트웨이의 잡음 문이 걸러냅니다.
- 음성 보고는 워크스테이션 TTS로 읽고, 이후 대화는 새 Haru 세션이 이어 받습니다. 보고와 대화 사이에 0.5초 정도 전환 간격이 있습니다.
- Haru 서버는 동시에 두 세션까지 받습니다. 폰 두 대 이상이 동시에 대화하면 나중 세션은 대화 없이 음성 보고만 듣습니다.
- 앱 설치는 Android 설치 확인 화면에서 보스가 직접 눌러야 끝납니다.
