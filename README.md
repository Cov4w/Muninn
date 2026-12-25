# Muninn

macOS 메뉴바에서 원격 Linux 서버의 부하와 연결 상태를 확인하고 과부하·연결 변경 알림을 받습니다. 메뉴바 아이콘을 클릭하면 CPU, RAM, Swap, 디스크, 온도, 네트워크, 가동 시간과 RSS 순 AI 에이전트 목록이 열립니다. Esc로 닫습니다.

Linux의 `muninn-agent`는 `/proc`과 `/sys`를 읽습니다. Mac의 `muninn-menubar-daemon`은 Tailscale TCP 연결에서 기기별 키로 HMAC 상호 인증을 마친 뒤에만 메트릭과 제어 메시지를 교환합니다. 양쪽은 `muninn-protocol`의 128 KiB 제한 NDJSON을 사용합니다. 데몬은 팝업을 열 때만 `muninn-menubar-popup`을 실행하고 stdin으로 표본을 전달합니다. 수집 주기는 팝업을 열면 2초, 닫으면 5초입니다. [설계와 성능 목표](docs/DESIGN.md)

기존 설치를 업그레이드할 때는 인증 도메인이 바뀌므로 Linux 에이전트와 Mac 앱을 함께 업데이트하세요. 기존 서비스와 자동 시작을 중지하고 아래 경로로 설정과 키를 옮긴 뒤 환경 변수 이름을 `MUNINN_*`로 변경하세요.

## 빠른 시작

각 호스트에서 Rust stable을 설치하고 저장소 루트에서 실행합니다.

### 루프백 테스트

`cargo test --workspace`로 인증과 수집 주기 전환을 포함한 테스트를 실행합니다. 실제 Linux 메트릭을 Mac에서 로컬 포트로 확인하려면 Linux에서 다음을 실행합니다.

```sh
umask 077
keys=$(mktemp)
printf 'mac01=%s\n' "$(openssl rand -hex 32)" > "$keys"
echo "$keys"
cargo run -p muninn-agent -- --bind 127.0.0.1:19480 --allow-loopback \
  --server-id my-linux-server --keys-file "$keys"
```

Mac에서 `ssh -N -L 127.0.0.1:19480:127.0.0.1:19480 <server-host>`를 유지합니다. 아래 Mac 설정에 `server_addr=127.0.0.1:19480`과 임시 파일의 키를 사용합니다. 테스트가 끝나면 에이전트와 터널을 중지하고 Linux에서 `rm "$keys"`로 임시 파일을 지웁니다.

### 운영용 Tailscale 정책

예시의 Mac `100.64.0.1`과 서버 `100.64.0.2`를 각 기기의 `tailscale ip -4` 결과로 바꿉니다. 기존 정책에 다음 Grant를 병합합니다. [Grants와 ACL 허용 규칙은 누적](https://tailscale.com/docs/features/access-control/grants/grants-explained)되므로 기본 전체 허용 등 같은 포트를 여는 규칙도 검토하고 다른 기기에서 접근이 차단되는지 확인합니다.

```json
{
  "grants": [
    { "src": ["100.64.0.1"], "dst": ["100.64.0.2"], "ip": ["tcp:19480"] }
  ]
}
```

### Linux 서버에 설치

```sh
cargo build --release -p muninn-agent
sudo ./scripts/install-linux-agent.sh
sudoedit /etc/muninn/agent.env /etc/muninn/keys.txt
```

설치 스크립트는 첫 인자로 다른 바이너리 경로도 받습니다. 설정 디렉터리는 0700, 새 파일은 0600으로 만들며 기존 설정을 보존합니다.

- `agent.env`에서 `MUNINN_BIND=100.64.0.2:19480`을 서버의 실제 주소로 바꾸고 `MUNINN_SERVER_ID=<server-id>`를 지정합니다. `MUNINN_ALLOWED_PEERS`에는 Mac의 Tailscale StableID 또는 정확한 Node.Name(끝의 점 포함)을 넣습니다. 서비스는 tailscaled의 whois 조회 실패 시 연결을 거절합니다.
- `keys.txt`에 기기별로 `mac01=<64자리 16진수>` 형식의 줄을 추가합니다. `openssl rand -hex 32`로 기기마다 새 키를 생성하고 안전한 경로로 해당 Mac에만 전달합니다. 예시의 꺾쇠는 제외합니다.

```sh
sudo systemctl enable --now muninn-agent.service
sudo systemctl status muninn-agent.service
```

설정 변경이나 재설치 후에는 `sudo systemctl restart muninn-agent.service`로 반영합니다.

### macOS 설정 및 패키징

```sh
config="$HOME/.config/muninn/config.txt"
mkdir -p "$(dirname "$config")"
(umask 077 && touch "$config")
chmod 600 "$config"
nano "$config"
```

다음 네 값을 입력합니다. `device_id`는 서버 키 파일의 등호 왼쪽, `psk_hex`는 오른쪽과 일치해야 합니다.

```ini
server_addr=100.64.0.2:19480
server_id=my-linux-server
device_id=mac01
psk_hex=<64자리 16진수>
```

```sh
./scripts/package-macos.sh
open "dist/Muninn.app"
```

스크립트는 두 실행 파일을 번들에 넣고 ad-hoc 서명을 검증한 다음 `dist/Muninn-macos-<arch>.zip`을 만듭니다. Apple 공증은 포함하지 않습니다. 설정을 바꾼 뒤에는 데몬을 종료하고 다시 엽니다.
