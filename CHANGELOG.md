# Changelog

이 파일의 형식은 [Keep a Changelog](https://keepachangelog.com/)를 따르고, 버전은 [Semantic Versioning](https://semver.org/)을 따릅니다.

## [0.1.0] - 2026-12-21

### Added

- Fold8용 Compose 음성 매니저 앱. 전면 카메라 프리뷰, 음성 지문 등록, 시선 게이트, 교정 사전, 고급 설정 UI.
- 워크스테이션 음성 서비스: ECAPA 화자 임베딩, YuNet+SFace 얼굴 임베딩, faster-whisper large-v3-turbo STT.
- 음성 지문 등록/확인과 오디오에 묶인 일회용 게이트 토큰.
- 무음 딜레이 기반 발화 묶음 처리, 끼어들기 시 TTS 일시정지·에코 가드·에이전트 중단.
- 전사 정제: 중복 제거, 교정 사전 치환, 문맥 보완, 원문/정제본 감사 기록.
- 교정 사전 학습(`learn_correction`), 저장·편집·삭제 UI.
- 대화 컴팩트: 턴/토큰 임계값과 요약 주기 분리 설정, 요약 저장·복원, 심층 에이전트 주입.
- tmux 고정 싱글톤 OMP 에이전트(`velody-agent`)로 Rex 탭 증식 방지.
- coralbricks `deepseek-v4.1-flash-value` 모델 사용.
- GitHub Actions 셀프호스티드 러너 릴리즈 워크플로와 서명 APK 빌드.
- Velo 스타일 인앱 업데이트 카드: GitHub Releases 확인, 릴리즈 노트, APK 다운로드 진행률, SHA-256 검증, 설치 프롬프트.

### Known limitations

- 16KB 페이지 정렬되지 않은 TFLite/CameraX 네이티브 라이브러리로 인해 Fold8 호환성 대화상자가 표시됩니다.
- 실제 얼굴 등록·승인 경로는 사용자 얼굴이 카메라에 보여야 검증됩니다.
- 시선 게이트는 머리 방향·눈 뜸 근사이며 홍채 시선 추적이 아닙니다.
