# 로고 이미지 생성 프롬프트

이미지 생성 모델로 Bium 앱 아이콘을 만들 때 쓰는 프롬프트다. 대부분의 이미지 모델은 영어 프롬프트를 더 정확히 따르므로 본문은 영어로 적었다.

## 1. 공통 설명 (모든 프롬프트 앞에 붙인다)

```
App icon for "Bium", a Windows disk cleanup utility. The name comes from the Korean word 비움, meaning "emptying" or "making space". The app scans drives, shows what takes up space as a treemap, and safely frees space.
Style: flat vector app icon, simple geometric shapes, bold shapes that stay readable at 16x16 pixels, centered on a rounded-square tile, solid colors, no gradients, no shadows, no 3D, no text, no letters except where requested.
Colors: deep navy #14213D, mint green #2EC4A6, light mint #A7F0DF, off-white #F5FAF8. Use at most three colors.
Output: square 1024x1024, plain background.
```

## 2. 방향별 프롬프트

시안 A ~ C와 같은 아이디어를 이미지 모델로 다시 해석하는 프롬프트와, 시안에 없는 방향 두 가지다.

### P1. 비워지는 원 (시안 A와 같은 아이디어)

```
A thick circular ring like a disk usage gauge, about three quarters complete. One small arc segment has detached from the gap and floats slightly outward, as if it is being removed to free space. Navy tile, mint ring, lighter mint for the floating segment. Minimal, calm, trustworthy.
```

### P2. ㅂ 그릇 (시안 B와 같은 아이디어)

```
The Korean letter ㅂ (bieup) drawn with thick rounded strokes so that it also looks like an open container or cup seen from the front. The lower compartment is filled with light mint, the upper compartment is empty. Off-white tile, navy strokes. Friendly and modern, Korean identity.
```

### P3. 비워진 칸 (시안 C와 같은 아이디어)

```
A treemap made of four rounded rectangles of different sizes inside a navy rounded-square tile. Three blocks are filled with shades of mint; one block in the top right is empty, shown only as a light outline, representing space that has been freed. Clean grid, generous spacing.
```

### P4. 쓸어 낸 자리 (새 방향)

```
A single smooth sweeping stroke, like one brush or wipe motion, clearing a clean area inside a rounded-square tile. Small square particles scatter away at the end of the stroke. Navy background, mint stroke. Suggests cleaning without depicting a literal broom or trash can.
```

### P5. 열린 상자와 여유 공간 (새 방향)

```
A flat front view of an open box or drawer, mostly empty, with a small mint check-shaped spark above it. Conveys "organized and spacious". Off-white tile, navy outline shapes, mint accent. No trash can, no recycle symbol.
```

## 3. 피할 것 (negative prompt를 지원하는 모델이면 넣는다)

```
text, words, letters, watermark, signature, gradient, glossy, 3D render, bevel, drop shadow, photo, realistic, trash can, recycle bin, broom, hard drive photo, clutter, thin lines, tiny details, more than three colors
```

- 휴지통·재활용 기호는 Windows 휴지통 아이콘과 헷갈리고, 이 앱이 파일을 바로 지우는 도구처럼 보이게 해서 뺀다.
- 얇은 선과 작은 장식은 작업 표시줄 크기(16 ~ 32px)에서 사라진다.

## 4. 만들고 나서 확인할 것

1. 결과를 32px, 16px로 줄여 봐도 모양을 알아볼 수 있는가(`docs/design/logo-drafts/preview.html`의 방식처럼).
2. 밝은 배경과 어두운 배경(Windows 다크 모드 작업 표시줄) 모두에서 보이는가.
3. 글자나 알 수 없는 기호가 섞여 있지 않은가(이미지 모델이 가짜 글자를 넣는 경우가 많다).
4. 다른 회사 로고와 비슷하지 않은가. 고른 뒤 이미지 검색으로 한 번 확인한다.
5. 쓰려는 이미지 모델의 이용 약관에서 생성물을 앱 아이콘(상업적 배포 포함)으로 써도 되는지 확인한다.

## 5. 앱에 넣을 때 필요한 파일

- 1024×1024 PNG(배경 투명 또는 타일 포함) 한 장이면 된다. SVG가 있으면 더 좋다.
- 받은 뒤 `npx tauri icon <파일>`로 모든 크기의 아이콘을 만들고, 설치 화면 아이콘과 이미지(`installerIcon`, `headerImage`, `sidebarImage`)도 같은 디자인으로 맞춘다.
- 생성 이미지는 경계가 흐릿할 수 있어, 필요하면 같은 모양을 SVG로 다시 그려 깔끔하게 만든다.
