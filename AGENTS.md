# Muninn 프로젝트 작업 지침

현재 작업 경로가 `~/orca/` 아래이므로, 모든 에이전트는 작업 전 반드시 `~/orca/AGENTS.md`를 먼저 읽고 Orca 공통 작업 규칙(멀티에이전트 4단계 오케스트레이션, Git 커밋 규칙, 자가 진화 심사)을 적용한다.

---

## 1. 프로젝트 개요 및 불변 제약

- **목표**: 원격 Linux 서버의 시스템 리소스(CPU, RAM, Disk, Swap, 온도, 네트워크, Uptime)와 AI 에이전트별 프로세스/리소스 사용량을 macOS 메뉴바에서 실시간 모니터링하고 연결 상태·과부하 알림을 제공하는 초경량 Rust 프로그램(`Muninn`) 개발.
- **절대 금지 사항**:
  - Electron, WebView, Chromium 기반 UI 사용 금지.
  - `~/orca/gear-battery-trace` 저장소 파일 수정 금지(읽기 참고만 허용).
  - `muninn-agent`의 `0.0.0.0` 기본 바인딩 금지(Tailscale 인터페이스/IP 전용, 로컬 테스트 시 `--allow-loopback`으로 `127.0.0.1`만 예외 허용).
  - 인증 완료 전 메트릭·제어 프레임 송수신 금지.

---

## 2. 워크스페이스 구조 (설계 확정 기준)

```text
sever-trace/ (Cargo Workspace: Muninn)
├── AGENTS.md                 # 본 프로젝트 지침 (~/orca/AGENTS.md 연결)
├── docs/
│   └── DESIGN.md             # 아키텍처, 기술 스택, 성능 목표, WBS, 다중 라운드 합의안
├── crates/
│   ├── muninn-protocol/         # 공유 와이어 프로토콜 v1, 상한 있는 NDJSON 프레이밍, HMAC 상호 인증
│   ├── muninn-agent/            # Linux 원격 서버 수집 데몬 (/proc, /sys, AI 에이전트 트리, systemd)
│   ├── muninn-menubar-daemon/   # macOS 메뉴바 백그라운드 데몬 (winit, tray-icon, notify-rust, TCP 클라이언트)
│   └── muninn-menubar-popup/    # macOS 온디맨드 팝업 대시보드 (eframe/egui, 상속 파이프 IPC)
└── scripts/                  # macOS .app 번들 패키징 및 Linux systemd 설치 스크립트
```

---

## 3. Git 브랜치 전략 및 커밋 규칙

### 브랜치 전략
- **`main`**: 항상 빌드·테스트·린트가 통과하는 안정 브랜치. 직접 기능 개발 커밋 금지(문서/초기 셋업은 승인 후 반영).
- **단기 작업 브랜치**: 작업 단위(Phase/WBS 항목)별로 분기 후 검증 완료 시 `main`에 병합하고 삭제한다.
  - `feat/<주제>`: 기능 추가 (예: `feat/protocol-v1`, `feat/linux-collector`, `feat/menubar-daemon`)
  - `fix/<주제>`: 버그·장애 수정 (예: `fix/wake-false-alert`)
  - `docs/<주제>`: 설계·운영 문서 작성 및 수정
  - `refactor/<주제>`: 동작 변화 없는 구조 개선
  - `chore/<주제>`: 빌드·CI·패키징 설정
- **병합 전 필수 조건**: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` 통과 및 독립 검토자(3단계) 확인 완료.

### 커밋 규칙 (`~/orca/AGENTS.md` 준수)
- 형식: `<타입>: <한글 요약>` (제목 끝 마침표 `.` 금지)
- 허용 타입: `feat`, `fix`, `docs`, `style`, `refactor`, `test`, `chore`, `perf`
- 상세 내역이 필요할 때만 한 줄 띄우고 `- ` 불릿으로 핵심 변경 기록.

---

## 4. 표준 검증 명령 (구현 단계 진입 후 적용)

```bash
# 포맷 검사
cargo fmt --all -- --check

# 정적 분석 (경고 0개 강제)
cargo clippy --workspace --all-targets -- -D warnings

# 전체 단위 테스트
cargo test --workspace

# 릴리즈 빌드 (macOS 데몬/팝업 및 Linux 에이전트)
cargo build --release --workspace
```

---

## 5. 성능 및 리소스 예산 (목표치 — 실측으로 검증)

- **macOS `muninn-menubar-daemon` (유휴, 팝업 닫힘)**: RSS ≤ 5 MB (목표 2~3 MB), 평균 CPU < 0.2%, 바이너리 < 3 MB
- **macOS `muninn-menubar-popup` (열림)**: 첫 렌더 < 250 ms, RSS ≤ 45 MB (닫힘 시 즉시 0 MB 반환), 변경 시에만 repaint
- **Linux `muninn-agent` (원격 Linux 서버)**: RSS ≤ 4 MB (목표 1.5~2.5 MB), 평균 CPU < 0.3% (300+ 프로세스 기준), 바이너리 < 2 MB, 정상 동작 시 디스크 쓰기 0

---

## 6. 멀티에이전트 역할 배정 기준

- **조율자**: 계획 수립, 브랜치·작업 범위 배정, 합의 기록 및 최종 통합.
- **구현자 (기본 Codex)**: `docs/DESIGN.md` 및 완료 기준에 따라 코드 구현과 단위 테스트 수행.
- **독립 검토자 (구현자와 분리)**: 요구사항 대조, 보안·경계 조건·회귀 점검, 릴리즈 실측 확인.
- **회고 (4단계)**: 반복 실패나 교훈 발생 시 자가 진화 심사를 거쳐 본 문서에만 반영(공통 규칙 자동 승격 금지).

---

## 7. 검증된 구현 교훈

- **macOS 팝업 포커스 복원**: `winit`은 `ActivationPolicy::Accessory`에서도 시작 시 포커스를 가져가므로, 데몬은 `with_activate_ignoring_other_apps(false)`를 지정하고 팝업은 `eframe::run_native` 전 `frontmostApplication`을 저장해 `on_exit`에서 복원한다.
- **`egui` 기호 렌더링**: 기본 폰트에 없는 유니코드 기호(`●`, `↓`, `↑`) 대신 `egui::Painter` 벡터 도형을 사용한다.
- **Linux 가상 FS 제외**: `/proc/mounts` 수집 시 `efivarfs`를 가상 파일시스템 제외 목록에 유지한다.
- **macOS 메모리 실측**: 공유 AppKit 프레임워크가 포함되는 `ps -o rss=` 대신 `footprint <pid>`로 실제 물리 메모리를 측정한다.
