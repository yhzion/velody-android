# Velody for Android

Galaxy Z Fold8에 설치해 Velo/Rex 세션을 음성으로 관리하는 PoC 안드로이드 앱과 워크스테이션 브리지입니다. 폰은 녹음·카메라 프레임·재생만 담당하고, STT·화자/얼굴 임베딩·정제·컴팩트·Rex 에이전트는 워크스테이션에서 처리합니다.

## 구성

- `app/`: Android 앱 (Kotlin, Compose, CameraX, TensorFlow Lite face-mesh + NNAPI)
- `backend/voice_service.py`: ECAPA 화자 임베딩, YuNet+SFace 얼굴 임베딩, faster-whisper STT
- `backend/voice_features.py`: 등록·확인·게이트 토큰·전사 정제·대화 컴팩트
- `backend/agent_tmux.py`, `backend/agent_system_prompt.md`: tmux 고정 싱글톤 OMP 에이전트
- `backend/server.py`: Fold8 브리지 (`/command`, `/stt`, `/voiceprint/*`, `/compact`, `/interrupt`)

## 버전 규칙

[Semantic Versioning 2.0.0](https://semver.org/)을 따릅니다.

- `MAJOR.MINOR.PATCH`를 `gradle.properties`의 `VELODY_VERSION_NAME`에 둡니다.
- 초기 개발 단계는 `0.x.y`입니다. 공개·안정 API가 확정되면 `1.0.0`으로 올립니다.
- 릴리즈 태그는 `vMAJOR.MINOR.PATCH`이며, CI가 태그와 버전이 일치하는지 검증합니다.
- 변경 요약은 `CHANGELOG.md`에 남깁니다.

현재 버전: `0.1.0`

## 로컬 빌드

```bash
# JDK 17, Android SDK가 있어야 합니다. sdk.dir은 local.properties에 둡니다.
./gradlew :app:assembleDebug
```

## 정식 릴리즈 (CI)

릴리즈는 GitHub Actions의 셀프호스티드 러너에서 빌드합니다.

1. `gradle.properties`의 `VELODY_VERSION_NAME`, `VELODY_VERSION_CODE`를 올립니다.
2. `CHANGELOG.md`에 변경 요약을 추가합니다.
3. 커밋 후 태그를 만들고 밀어옵니다.

```bash
git tag -a v0.1.0 -m "Velody v0.1.0"
git push origin v0.1.0
```

`.github/workflows/release.yml`이 다음을 수행합니다.

- 태그가 SemVer 버전과 일치하는지 검증
- 시크릿에서 릴리즈 키스토어 복원
- `./gradlew :app:assembleRelease`로 서명 APK 빌드
- `apksigner`로 서명 검증
- GitHub Release와 APK 에셋 업로드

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
# 러너 상태
gh api repos/yhzion/velody-android/actions/runners --jq '.runners[] | "\(.name) \(.status)"'
systemctl --user status 'actions.runner.*'
```

## 워크스테이션 서비스

```bash
systemctl --user status velody-voiceprint.service
systemctl --user status velody-bridge.service
```

- `velody-voiceprint.service`: `127.0.0.1:8130` (ECAPA, YuNet+SFace, faster-whisper)
- `velody-bridge.service`: `0.0.0.0:8120` (Fold8에서 접근)

## 주요 엔드포인트

| 경로 | 설명 |
|---|---|
| `GET /health` | 브리지·LLM·음성·TTS·Rex 상태 |
| `POST /stt` | faster-whisper 전사 (게이트 토큰 선택) |
| `POST /voiceprint/enroll` | 음성+얼굴 등록 |
| `POST /voiceprint/verify` | 화자·얼굴 확인 후 일회용 게이트 토큰 발급 |
| `POST /command` | 음성/텍스트 명령, 정제, 교정 사전, 컴팩트 요약 주입 |
| `POST /compact` | 대화 이력 요약 생성 |
| `POST /interrupt` | tmux 싱글톤 OMP 에이전트 중단 |

## 알려진 제한

- TFLite 2.14와 CameraX 1.6.2 네이티브 라이브러리가 16KB 페이지 정렬이 아닙니다. Fold8에서 호환성 대화상자가 뜨지만 앱은 동작합니다. 양산 전에 16KB 정렬된 아티팩트로 올려야 합니다.
- 음성 지문 게이트는 전면 카메라 얼굴 확인을 요구하므로 앱이 화면에 떠 있어야 합니다.
- 시선 게이트는 MediaPipe face-mesh의 머리 방향·눈 뜸 근사이며 홍채 시선 추적은 아닙니다.
- 음성 지문·시선 게이트를 끄면 주변 소리도 명령으로 들릴 수 있습니다.
- 실제 얼굴 등록·승인 경로는 사용자가 직접 얼굴을 보고 등록해야 검증됩니다.
