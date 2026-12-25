# Muninn 설계서 (합의안 v2.1)

> **문서 상태**: 설계 및 독립 검증 완료 (Round 1~2 합의, 구현 착수 전 사용자 최종 승인 대기)  
> **참고 프로젝트**: `~/orca/gear-battery-trace` (읽기 전용 참고, 수정 없음)  
> **공통 규칙**: `~/orca/AGENTS.md` 및 프로젝트 [`AGENTS.md`](../AGENTS.md)

---

## 1. 프로젝트 목표 및 범위

`cova_linux` 원격 서버의 시스템 리소스와 AI 에이전트별 프로세스·리소스 사용량을 macOS 메뉴바에서 실시간으로 모니터링하고, 서버 연결 상태 및 과부하 알림을 제공하는 초경량 Rust 프로그램 `Muninn`를 설계한다.

### 핵심 요구사항
- **모니터링 항목**: CPU, RAM, Disk, Swap, 온도(Temperature), 네트워크(RX/TX), Uptime
- **AI 에이전트 추적**: AI 에이전트별 프로세스 목록 및 리소스 사용량(CPU%, RSS, 프로세스 수, 실행 시간)
- **상태 및 알림**: 서버 연결 상태(`Connected` / `Degraded` / `Reconnecting` / `Offline`) 및 과부하·연결 끊김·복구 OS 알림
- **아키텍처 제약**: 저메모리, 저전력, 최소 의존성, **Electron 및 WebView 전면 금지**
- **통신 환경**: Tailscale 기반 안전 통신 및 상호 인증

---

## 2. `gear-battery-trace` 분석 및 계승/개선 사항

`~/orca/gear-battery-trace`의 실제 구현(`low_memory.rs`, `tray.rs`, `notifier.rs`, `gauge.rs`, `instance_lock.rs`, `autostart.rs`, `scripts/package-macos.sh`)에서 검증된 최적화 패턴을 계승하고, 원격 서버 모니터링 특성에 맞게 개선한다.

| 영역 | `gear-battery-trace` 검증 패턴 | `Muninn` 적용 및 개선 |
| --- | --- | --- |
| **저메모리 구조** | `winit` + `tray-icon` 데몬(~1.6 MB) + `--popup` 서브프로세스(`eframe`) 분리 | **2개 실행 파일로 완전 분리**: `.app/Contents/MacOS/` 안에 `muninn-menubar-daemon`(UI/GPU 의존성 0)과 `muninn-menubar-popup`(`eframe`/`egui`) 배치 |
| **데몬 ↔ 팝업 IPC** | `state.txt` 파일 1초 폴링 + stdout 시그널(`QUIT`, `RELOAD_CONFIG`) | **상속 파이프(`stdin`/`stdout`) NDJSON 스트리밍** (라인 상한 128 KiB, drop-oldest)으로 디스크 I/O 제거 및 즉시 반영 |
| **macOS 메뉴바 UX** | `ActivationPolicy::Accessory`, `LSUIElement=true`, 템플릿 아이콘, 노치 회피용 짧은 타이틀 | 동일 적용 (예: `● 24%`, 우클릭 상단 요약 항목 + 좌클릭 팝업 대시보드) |
| **팝업 생명주기** | `PopupManager`: PID 매칭 회수, 250ms 연타 디바운스 | 계승 + `Drop` 구현, EOF 후 잔존 팝업 비동기 제한시간(1s) 강제 종료·`wait()` 회수, 이전 세대 이벤트 무시 |
| **알림 엔진** | `notify-rust` + 기기별 히스테리시스 상태 머신 | 계승 + 항목별 지속 시간(예: 30s), 히스테리시스, 쿨다운, **macOS Sleep/Wake 유예 기간(15s)** 추가 |
| **운영 안정성** | `flock` 단일 인스턴스 락, `LaunchAgent`, `opt-level="s"` + LTO + strip | 동일 적용 + `.app` 번들 2-바이너리 `codesign --deep` 검증 |

---

## 3. 시스템 아키텍처

```mermaid
flowchart LR
    subgraph Linux["cova_linux (systemd)"]
        PROC["/proc & /sys<br/>(Direct Reader)"] --> COLLECT["muninn-agent Collector<br/>(boot_id, pid, starttime)<br/>Nearest AI-Agent Ancestor"]
        COLLECT --> AUTH_S["Tailscale-bound TCP Server<br/>HMAC-SHA256 Mutual Auth<br/>+ Optional LocalAPI whois"]
    end

    AUTH_S <-->|"Tailscale WireGuard<br/>Bounded NDJSON (<=128 KiB)"| NET_C

    subgraph Mac["macOS (.app Bundle)"]
        subgraph Daemon["muninn-menubar-daemon (No GPU/eframe)"]
            NET_C["TCP Client & Reconnect<br/>(Adaptive 2s/5s, Wake Reset)"]
            NET_C --> TRAY["winit + tray-icon<br/>(Menu Bar & Quick Menu)"]
            NET_C --> ALERT["Hysteresis Alert Engine<br/>(notify-rust)"]
            NET_C --> PIPE["PopupManager<br/>(stdin/stdout NDJSON Pipe)"]
        end
        PIPE <-->|"On-demand Spawn<br/>Reclaimed on Close"| POPUP["muninn-menubar-popup<br/>(eframe / egui Dark Dashboard)"]
    end
```

### Cargo Workspace 구성
1. **`crates/muninn-protocol`**:
   - 버전 명시 스키마(`v1`): `AuthChallenge`, `AuthClientProof`, `AuthServerProof`, `ClientControl`(샘플링 모드 전환: Active 2s / Idle 5s), `MetricSnapshot`, `SystemMetrics`, `AgentGroupMetrics`, `Heartbeat`.
   - 상한 있는 NDJSON 프레이머 (`MAX_LINE_BYTES = 131_072` (128 KiB), 단일 프레임 수신 마감 시간 5s).
   - HMAC-SHA256 상호 인증 프리미티브 (`sha2`, `hmac`, `subtle`, `getrandom`).
2. **`crates/muninn-agent`** (Linux 수집 데몬):
   - `/proc` 및 `/sys` 직접 파싱(외부 시스템 정보 크레이트 배제).
   - Tailscale 인터페이스(`100.x.y.z`) 전용 TCP 리스너 + 인터페이스 지연 기동/IP 변경 자동 재바인딩.
   - `systemd` 서비스(`After=tailscaled.service`, `Wants=tailscaled.service`, `Restart=on-failure`).
3. **`crates/muninn-menubar-daemon`** (macOS 백그라운드 데몬):
   - `winit` 최소 이벤트 루프 + `tray-icon` + `notify-rust` + `std::net` 클라이언트 스레드.
   - `eframe`/OpenGL/Metal 의존성 완전 제거로 상주 메모리와 바이너리 크기 최소화.
4. **`crates/muninn-menubar-popup`** (macOS 온디맨드 팝업 UI):
   - `eframe`/`egui` 기반 다크 테마 대시보드 (CPU/RAM/Swap/Disk 게이지·바, 온도/네트워크/Uptime, AI 에이전트별 리소스 테이블, 연결 상태 및 설정).
   - 데몬이 `stdin`/`stdout` 파이프로 스냅샷을 푸시하며, 창을 닫으면 프로세스가 종료되어 GPU 메모리를 OS에 즉시 반환.

---

## 4. 기술 선택별 장단점 및 대안 검증

### 4.1 전송 프로토콜: Bounded TCP + NDJSON (`std::net`)
| 대안 | 장점 | 단점 | 채택 여부 |
| --- | --- | --- | --- |
| **A. Tailscale TCP + 상한 NDJSON (`std::net`)** | `tokio`/`hyper`/`reqwest` 불필요, 최저 RSS·바이너리 크기, 양방향 제어(2s/5s 전환·Heartbeat) 단순 | 브라우저/HTTP 프록시 호환성 없음(불필요) | **채택** |
| B. HTTP/1.1 SSE | `curl` 디버깅 용이, 표준 프로토콜 | 단방향(모드 전환 시 별도 요청 필요), HTTP 파서·청크 처리 추가 | 기각 |
| C. `ssh cova_linux muninn-agent --stdio` | 리스닝 포트 불필요, 기존 SSH 키 재활용 | macOS에 `ssh` 자식 프로세스(~6~10 MB RSS) 상주, `LaunchAgent` 부팅 시 키/에이전트 마찰 | 기각 |
| D. gRPC / WebSocket + mTLS (`tonic`+`tokio`+`rustls`) | 강력한 표준 스키마·TLS | 의존성·컴파일 시간·바이너리(+5~10 MB)·RSS(~15~25 MB) 과다 | 기각 |

### 4.2 인증 및 접근 제어: 다층 방어 (Tailscale ACL + HMAC-SHA256 상호 인증 + LocalAPI `whois`)
- **위협 모델 반영 (독립 검토 반영)**: Tailscale의 기본 정책은 Tailnet 전체 허용(`allow all`)이므로, IP 바인딩이나 정적 Bearer 토큰만으로는 같은 Tailnet 내 타 기기 침해나 토큰 유출/리플레이에 취약하다.
- **확정 설계**:
  1. **네트워크 계층**: Tailscale WireGuard 암호화 + 배포 문서에 최소 권한 Tailnet Grants/ACL(특정 Mac 기기만 포트 `19480` 허용) 필수 안내.
  2. **바인딩 계층**: `muninn-agent`는 Tailscale IP에만 바인딩(`0.0.0.0` 코드 레벨 차단, 로컬 개발용 `--allow-loopback`만 `127.0.0.1` 허용). 부팅 지연 및 IP 변경 시 탐색·재바인딩 루프 동작.
  3. **피어 신원 검증 (`whois`)**: `require_tailscale_whois = true`(운영 권장) 모드에서는 `/var/run/tailscale/tailscaled.sock`으로 피어 노드/태그 화이트리스트 검증 수행. **소켓 부재·조회 실패 시 fail-closed(즉시 거부)**.
  4. **애플리케이션 계층 상호 인증 (HMAC-SHA256 Challenge-Response)**:
     - 기기별 키(`device_id -> 256-bit PSK`, `0600` 파일 / macOS Keychain) 사용.
     - 매 연결마다 서버·클라이언트 양측이 신규 32B 랜덤 난수(`server_nonce`, `client_nonce`) 생성.
     - 역할별 도메인 분리 + 고정 길이/길이-프리픽스 정규 인코딩으로 클라이언트 증명 및 **서버 신원 증명**을 상수시간(`subtle`) 비교.
     - **검증 완료 전 어떠한 메트릭·제어 데이터도 송수신 금지** (`Unauthenticated -> Authenticated` 엄격 상태 머신).
     - 핸드셰이크 전체 마감 5s, IP별 5회 연속 인증 실패 시 60초 차단.
  5. **타임아웃 분리**:
     - 소켓 읽기 타임아웃(5s)과 연결 생존 판정(15s heartbeat liveness)을 분리하여 정상 유휴 상태에서의 오탐 끊김 방지.
     - 단일 프레임(≤128 KiB) 수신 전체 마감 5s 적용으로 slow-loris 방어.

### 4.3 Linux 리소스 & AI 에이전트 수집: `/proc`·`/sys` 직접 파싱 vs `sysinfo`
| 대안 | 장점 | 단점 | 채택 여부 |
| --- | --- | --- | --- |
| **A. `/proc`·`/sys` 직접 파싱 (`libc` 최소 사용)** | 최저 RSS(~1.5~2.5 MB), 필요한 파일만 정확히 읽어 CPU 최소화, 픽스처 디렉터리로 결정적 단위 테스트 가능 | 커널 포맷 엣지 케이스를 직접 처리해야 함 | **채택** |
| B. `sysinfo` 크레이트 | 빠른 초기 구현, 크로스플랫폼 | 불필요한 전체 시스템 스캔·힙 할당, `starttime`/최인접 트리/cgroup 커스텀 제어 제약 | 기각 |

#### AI 에이전트 프로세스 귀속 규칙 (독립 검토 반영)
- **프로세스 정체성 키**: `(boot_id, pid, starttime_ticks)` (`/proc/sys/kernel/random/boot_id` + `/proc/<pid>/stat` field 22). PID 재사용이나 수집 도중 PID 교체 시 직전 샘플과 매칭하지 않고 신규 프로세스로 초기화.
- **최인접 루트 귀속 (Nearest AI-Agent Ancestor)**: 스냅샷 내 `(pid -> ppid)` 트리에서 부모 방향으로 탐색해 **가장 먼저 매칭되는 AI 에이전트**에 CPU%와 RSS를 귀속한다.
  - 중첩 실행(예: `orca` → `codex` → `cargo`) 시 `cargo`는 `codex`에 귀속되어 이중 집계를 방지한다.
  - 수집 도중 부모 소실(reparenting to PID 1) 시 고아 프로세스를 안전하게 미분류/단독 처리.
- **분류 규칙**: 내장 기본 규칙(`claude`, `codex`, `gemini`/`antigravity`, `opencode`, `cursor`, `orca`/`orcad`, `ollama`/`vllm`/`llama-server`) + 사용자 설정 규칙. `node`/`python` 래퍼 실행 프로세스는 `argv[1..]` 스크립트/패키지명까지 매칭(`cmdline` NUL 분리, 4 KiB 상한).
- **메모리 지표**: 매 주기 `VmRSS` 수집, 선택적 `smaps_rollup`(PSS)는 10초 주기 저빈도 수집.
- **전용 cgroup v2 보조 검증**: Phase 0.5에서 `cova_linux`의 실제 cgroup 계층 확인 후, 독립 scope/slice가 존재하는 에이전트에 한해 `cpu.stat`/`memory.current` 비교 옵션 검토.
- **시스템 리소스 엣지 케이스**:
  - 커널 스레드(`PPID=2` 또는 `PID=2`, `cmdline` 비어 있음) 제외.
  - 디스크: 가상 FS(`tmpfs`, `devtmpfs`, `proc`, `sysfs`, `overlay`, `squashfs`, `fuse.*`) 제외 및 동일 `st_dev` 중복 마운트 제거.
  - 온도: `/sys/class/hwmon`(`coretemp`/`k10temp`/`zenpower`/`acpitz` 우선) → `/sys/class/thermal` 폴백 → 센서 부재 시 `N/A`.

### 4.4 macOS UI & 저메모리 전략: 2-바이너리 분리 + 상속 파이프
| 대안 | 장점 | 단점 | 채택 여부 |
| --- | --- | --- | --- |
| **A. `.app` 내 2-바이너리(`daemon` + `popup`) + 상속 파이프** | 데몬에서 `eframe`/GPU 의존성 완전 제거(최저 바이너리·RSS), 고아 소켓 없음, UI 크래시 격리 | `.app` 번들 패키징 시 바이너리 2개 포함 및 `codesign --deep` 필요 | **채택** |
| B. 단일 바이너리(`--popup` 플래그) + `state.txt` | 패키징 단순 (`gear-battery-trace` 방식) | 데몬 바이너리에 `eframe`/GPU 심볼·프레임워크 링크, 디스크 폴링 I/O | 기각 |
| C. 상주 단일 프로세스 (`eframe` 상시 실행) | 팝업 오픈 지연 0ms | 백그라운드 GPU/GUI 컨텍스트 상주로 RSS 40~80 MB+ | 기각 |
| D. Unix Domain Socket IPC | 다중 클라이언트 확장 가능 | 비정상 종료 시 고아 `.sock` 파일 정리 및 권한 관리 필요 | 기각 |

#### macOS 절전(Sleep/Wake) 및 팝업 회수 안전장치
- **Wake 감지 및 허위 경보 방지**: 폴링 간격 급점프(`dt > 3 * interval`) 또는 macOS Wake 이벤트 감지 시 즉시 TCP 소켓 리셋·재연결, delta 기준값 초기화, **Wake 후 첫 정상 표본 수신 또는 15초 유예 기간** 동안 오프라인/과부하 알림 억제.
- **팝업 회수**: `PopupManager`에 `Drop` 구현, 파이프 EOF 후에도 잔존하는 팝업에 비동기 제한시간(1s) 후 `kill()` + `wait()` 수행, 세대/PID 불일치 이전 팝업 이벤트 무시.

---

## 5. 성능 목표 (설계 목표 — 미검증)

> 아래 수치는 **설계 목표(Target)**이며, Phase 0.5 스파이크 및 Phase 5 실서버(`cova_linux` ↔ macOS) 프로파일링 전까지 **미검증** 상태로 관리한다.

| 대상 | 지표 | 목표치 | 측정 방법 |
| --- | --- | --- | --- |
| **macOS `muninn-menubar-daemon`** (유휴, 팝업 닫힘) | RSS 메모리 | ≤ 5 MB (목표 2~3 MB) | `ps -o rss=`, `vmmap --summary` (release) |
| **macOS `muninn-menubar-daemon`** | 평균 CPU | < 0.2% | `top -l 10 -stats cpu` / Activity Monitor |
| **macOS `muninn-menubar-daemon`** | 바이너리 크기 | < 3 MB | `ls -lh` (`opt-level="s"`, LTO, strip) |
| **macOS `muninn-menubar-popup`** (열림) | 첫 렌더 지연 | < 250 ms | 프로세스 spawn → 첫 프레임 로그 타임스탬프 |
| **macOS `muninn-menubar-popup`** (열림 / 닫힘) | RSS 메모리 | ≤ 45 MB / 닫힘 시 0 MB | 팝업 실행 중·종료 후 프로세스 메모리 확인 |
| **Linux `muninn-agent`** (`cova_linux`) | RSS 메모리 | ≤ 4 MB (목표 1.5~2.5 MB) | `/proc/<pid>/status` `VmRSS` (release) |
| **Linux `muninn-agent`** | 평균 CPU | < 0.3% (300+ 프로세스, 2s 주기) | `pidstat -p <pid> 2 30` |
| **Linux `muninn-agent`** | 바이너리 크기 | < 2 MB | `ls -lh` (release stripped) |
| **Linux `muninn-agent`** | 정상 동작 디스크 쓰기 | 0 B/s | `/proc/<pid>/io` `write_bytes` 확인 |

---

## 6. WBS (Work Breakdown Structure)

| Phase | 작업 내용 | 핵심 산출물 | 완료 기준 (DoD) |
| --- | --- | --- | --- |
| **Phase 0** | Cargo Workspace 스캐폴딩, `AGENTS.md` 확정, Git 브랜치 전략 적용 | `Cargo.toml`, 4개 크레이트 뼈대, `rust-toolchain.toml` | `cargo check --workspace` 통과 |
| **Phase 0.5 (선검증 게이트)** | **고위험 항목 선검증 스파이크** (본 구현 진입 전 필수 통과) | 프로토타입 벤치마크·장애 주입 테스트 결과 | ① 양 OS release 바이너리 크기·RSS 1차 실측 ② HMAC 상호 인증·차단·fail-closed `whois`·재바인딩 검증 ③ `(boot_id, pid, starttime)` 최인접 귀속 & `cova_linux` cgroup 확인 ④ 느린 전송·128 KiB 경계·EOF 잔존 팝업 회수·Wake 리셋 테스트 |
| **Phase 1** | `muninn-protocol` 구현 | 스키마 v1, 상한 NDJSON 프레이머, HMAC 상호 인증 | 단위 테스트 + 경계/오류 페이로드 테스트 + `clippy` 0경고 |
| **Phase 2** | `muninn-agent` (Linux 데몬) 구현 | `/proc`·`/sys` 수집기, AI 에이전트 트리 분류기, Tailscale 리스너·재바인딩, `systemd` 유닛 | 픽스처 단위 테스트(PID 교체·부모 소실·중첩 루트·가상 FS 제외) 통과 |
| **Phase 3** | `muninn-menubar-daemon` 구현 | TCP 클라이언트(적응형 2s/5s, 백오프, Wake 리셋), 트레이 아이콘/타이틀/메뉴, 알림 히스테리시스, `PopupManager`, `flock`, `LaunchAgent` | 연결 끊김·Wake·EOF 회수·히스테리시스 단위 테스트 통과 |
| **Phase 4** | `muninn-menubar-popup` UI 구현 | `eframe`/`egui` 다크 대시보드(리소스 게이지/바, AI 에이전트 테이블, 연결 상태, 설정) | 상속 파이프 실시간 갱신, 변경 시에만 repaint, 닫힘 시 즉시 종료 확인 |
| **Phase 5** | 통합 테스트, 프로파일링, 패키징 | `cova_linux` ↔ macOS 실환경 연동, `.app` 번들(`codesign --deep`), `systemd` 설치 스크립트 | 5절 성능 목표 실측 완료, 장시간 안정성(절전/복귀·Tailscale 재시작) 검증 |

---

## 7. 다중 라운드 독립 검증 요약 및 결정 근거

### 수행 내역
- **역할 배정 (고위험·복잡 설계)**: 조율자(Antigravity) + 독립 검토자(Codex `gpt-6.3-astra`, `effort=low`, 코드·Git 변경 없음).
- **Round 1 (초안 v1 → 독립 반론)**:
  - Codex가 Tailscale 공식 ACL 문서, Linux `/proc`·`cgroup v2` 커널 문서, `proc_pid_stat(5)`, Rust `std::process::Child` 문서를 대조해 6개 핵심 위험(Tailscale 기본 전체 허용 정책, 정적 Bearer 재사용, PID 재사용·중첩 루트 오귀속, 절전 후 허위 경보, 단일 바이너리 UI 의존성, 성능 수치 미검증) 지적.
- **Round 2 (수정안 v2 → 최종 검증)**:
  - 6개 쟁점을 모두 수용·보강(HMAC-SHA256 상호 인증, `(boot_id, pid, starttime)` 최인접 귀속, 상속 파이프 + 2-바이너리 분리, Wake 유예·기준값 리셋, Phase 0.5 게이트 신설).
  - Codex **Approved with Notes (Phase 0.5 진입 합의)** 반환 및 최종 보완 사항(기기별 키·도메인 분리 고정 인코딩·인증 전 데이터 금지·fail-closed `whois`·읽기/생존/프레임 타임아웃 분리·EOF 후 잔존 팝업 비동기 종료) 반영 완료.

### 남은 미검증 항목 (Phase 0.5 및 Phase 5에서 실측·검증)
1. 인증 실패 차단·fail-closed `whois`·Tailscale 주소 변경 시 자동 재바인딩 실동작
2. 느린 전송(slow-loris) 및 128 KiB 경계 패킷 처리
3. `/proc` 수집 도중 PID 교체 및 부모 프로세스 소실(reparenting) 처리, `cova_linux` 실제 cgroup 계층
4. EOF 후 살아 있는 팝업의 비동기 제한시간 종료·회수 및 이전 세대 이벤트 무시
5. macOS Sleep/Wake 직후 첫 정상 표본 수신 전 허위 경보 억제
6. 2-바이너리 `.app` 번들 서명(`codesign --deep`)·실행 및 양 OS release RSS/CPU/바이너리 크기 실측
