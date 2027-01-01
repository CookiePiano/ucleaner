<h1 align="center">
  <img src="assets/linux/io.github.cookiepiano.UCleaner.svg" width="128" alt="UCleaner 아이콘"><br>
  UCleaner
</h1>

<h3 align="center">버튼 한 번으로 끝나는 Ubuntu용 정리 앱</h3>

<p align="center">
  켜면 정리할 수 있는 용량이 바로 보이고, 버튼을 한 번 누르면 끝납니다.<br>
  사진, 문서, 비밀번호는 지우지 않습니다. 휴지통은 직접 켰을 때만 비웁니다.
</p>

<p align="center">
  <a href="#기능">기능</a> ·
  <a href="#설치">설치</a> ·
  <a href="#라이선스">라이선스</a> ·
  <a href="README.en.md">English</a>
</p>

![첫 화면, 왼쪽은 밝은 화면이고 오른쪽은 어두운 화면](docs/images/main-ko.webp)

<p align="center">
  <img src="docs/images/clean-ko.webp" width="49%" alt="버튼을 눌러 정리하는 모습">
  <img src="docs/images/choose-ko.webp" width="49%" alt="정리할 항목을 고르는 모습">
</p>

## 기능

- **한 번에 정리**: 브라우저와 앱의 임시 파일, 오래된 시스템 기록, 오류 보고서를 버튼 하나로 정리합니다.
- **항목 고르기**: 항목마다 용량을 보고 켜거나 끕니다. 시스템 기록은 최근 1일, 7일, 30일 중에서 남길 기간을 고릅니다.
- **로그인 유지**: 브라우저와 앱은 임시 파일만 지워서 로그인과 설정이 남습니다. 열려 있으면 건드리지 않습니다.
- **실수 방지**: 휴지통과 앱의 이전 버전은 처음에 꺼져 있습니다. 켜면 되돌릴 수 없다고 알려 줍니다.
- **비밀번호는 한 번만**: 시스템 파일을 정리할 때 한 번만 묻습니다. 취소해도 비밀번호가 필요 없는 항목은 정리합니다.
- **조용한 앱**: 버튼을 누를 때만 정리합니다. 인터넷에 연결하지 않고, 사용 정보를 모으지 않습니다.

한국어와 영어, 밝은 화면과 어두운 화면을 지원합니다. 스크린 리더는 아직 지원하지 않습니다.

## 설치

Ubuntu 26.04의 Intel/AMD 64비트(x86_64) PC가 필요합니다. [Releases](../../releases)에서 `.deb` 파일을 내려받습니다.

- **설치**: 내려받은 폴더에서 `sudo apt install ./ucleaner_*_amd64.deb`를 실행하고, 앱 메뉴에서 UCleaner를 엽니다.
- **업데이트**: 앱이 새 버전을 알려 주지는 않습니다. 이전 `.deb` 파일을 지우고 새 파일을 내려받아 같은 명령을 실행합니다. 설정은 유지됩니다.
- **삭제**: `sudo apt remove ucleaner`를 실행합니다.

문제가 있으면 [Issues](../../issues)에 알려 주십시오. 보안 문제는 [공개하지 않고 알리는 방법](SECURITY.md)이 따로 있습니다.

<details>
<summary>정리하는 항목</summary>

| 항목 | 내용 | 기본값 | 비밀번호 |
|---|---|---|---|
| 인터넷 임시 파일 | Firefox, Chrome, Chromium, Edge, Brave의 캐시 | 켜짐 | |
| 앱 임시 파일 | Discord, Slack, Thunderbird, VS Code의 캐시. 있을 때만 보임 | 켜짐 | |
| 오래된 시스템 기록 | 최근 1일, 7일, 30일보다 오래된 로그 | 켜짐 | 필요 |
| 최근 연 파일 목록 | 목록만 비우고 파일은 그대로 둠 | 꺼짐 | |
| 휴지통 | 비우면 되돌릴 수 없음 | 꺼짐 | |
| 앱의 이전 버전 | 새 버전으로 바뀐 Snap의 이전 버전 | 꺼짐 | 필요 |
| 사진 미리보기 | 파일 관리자가 만들어 둔 작은 그림 | 항상 | |
| 오류 보고서 | 프로그램이 갑자기 멈췄을 때 남은 기록 | 항상 | 일부 |
| 시스템이 받아 둔 설치 파일 | APT가 내려받아 둔 패키지 파일. 다운로드 폴더는 건드리지 않음 | 항상 | 필요 |

"항상"인 세 가지는 앱에서 "그 밖의 임시 파일" 한 줄로 보입니다.

</details>

<details>
<summary>단축키</summary>

| 키 | 하는 일 |
|---|---|
| `Enter` | 정리 |
| `Esc` | 뒤로 |
| `Ctrl+Q` `Ctrl+W` | 닫기 |

항목은 마우스로 골라야 합니다.

</details>

<details>
<summary>직접 빌드하기</summary>

Rust 1.95 이상이 필요합니다.

```sh
cargo xtask package   # dist/ 에 .deb 만들기
cargo nextest run     # 임시 폴더만 사용하는 테스트
```

시스템 파일은 설치된 `/usr/libexec/ucleaner/ucleaner-helper`가 정리합니다. 설치하지 않고 앱만 실행하면 비밀번호가 필요한 항목은 정리할 수 없습니다.

</details>

## 라이선스

무료로 쓰고, 고치고, 다시 배포할 수 있습니다. [MIT](LICENSE-MIT)와 [Apache-2.0](LICENSE-APACHE) 중에서 고르면 됩니다.

함께 배포하는 글꼴, 아이콘, 라이브러리의 라이선스는 패키지의 `THIRD-PARTY-NOTICES.txt`에 있습니다. Canonical과 관련이 없는 앱이며, Ubuntu는 Canonical Ltd.의 상표입니다.
