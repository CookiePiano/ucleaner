# 보안 문제 알리기

보안 문제는 Issues에 올리지 말고 [비공개로 알려 주십시오](../../security/advisories/new). GitHub의 Security 탭에서 "Report a vulnerability"를 눌러도 됩니다.

다음 내용을 적어 주시면 도움이 됩니다.

- UCleaner 버전(`ucleaner --version`)과 Ubuntu 버전
- 문제를 다시 일으키는 방법
- 그 문제로 할 수 있게 되는 일

고친 내용은 가장 최근 버전에만 반영합니다.

특히 다음과 같은 문제를 찾고 있습니다.

- root 권한으로 실행되는 `/usr/libexec/ucleaner/ucleaner-helper`가 정해진 작업이 아닌 일을 하게 만드는 방법
- 정해진 폴더 밖의 파일을 지우게 만드는 방법

---

# Reporting a security problem

Please do not use Issues for security problems. [Report them privately](../../security/advisories/new) instead, or press "Report a vulnerability" in the Security tab on GitHub.

It helps to know:

- the version of UCleaner (`ucleaner --version`) and of Ubuntu
- how to make the problem happen again
- what it allows somebody to do

Only the latest version receives fixes.

We are especially interested in ways to:

- make `/usr/libexec/ucleaner/ucleaner-helper`, which runs as root, do anything but its fixed tasks
- make the app remove files outside of the folders it is meant for
