# 설치·제거 화면에 쓰는 BMP 이미지를 로고(src/assets/logo.svg)와 Pretendard 글꼴로 만든다.
# 로고나 색을 바꾸면 다시 실행한다: powershell -File windows/make-installer-images.ps1 (src-tauri에서, npm install 후)
#
# GDI+(System.Drawing)로 그리면 작은 한글의 획이 뭉개지고(14px "비움"이 "비음"처럼 보임) Pretendard 같은
# OTF/가변 글꼴을 쓰기 어렵다. 그래서 HTML로 그리고 Microsoft Edge(헤드리스)로 찍은 뒤 24비트 BMP로 바꾼다.
#
# 이미지는 기준 크기(머리 150x57, 옆 164x314)의 3배로 만든다. 설치 프로그램(installer.nsi의 BiumFitImage)이
# 실행 중에 이미지 칸의 실제 픽셀 크기로 줄여 그린다. 칸 크기는 언어(한국어는 대화 상자가 넓고 낮다)와
# 화면 배율(125%, 150% 등)에 따라 달라서, 작은 이미지를 늘리면 깨지고 큰 이미지를 줄이면 깨끗하다.
$scale = 3
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Resolve-Path (Join-Path $here '..\..')
$logoSvg = Get-Content -Raw -Encoding UTF8 (Join-Path $root 'src\assets\logo.svg')
$fontPath = Join-Path $root 'node_modules\pretendard\dist\web\variable\woff2\PretendardVariable.woff2'
if (-not (Test-Path $fontPath)) { throw "Pretendard not found. Run npm install in bium/ first: $fontPath" }
$edge = @(
  "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
  "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $edge) { throw 'Microsoft Edge not found' }

# 글꼴은 data URL로 넣는다. file:// 페이지에서 다른 파일의 글꼴을 읽는 것은 Chromium이 막는다.
$fontData = [Convert]::ToBase64String([IO.File]::ReadAllBytes($fontPath))
$logo = 'data:image/svg+xml;base64,' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($logoSvg))
$style = @"
@font-face { font-family: 'Pretendard Variable'; font-weight: 45 920; src: url(data:font/woff2;base64,$fontData) format('woff2'); }
html, body { margin: 0; overflow: hidden; }
body { font-family: 'Pretendard Variable'; -webkit-font-smoothing: antialiased; }
"@

$pages = @{
  # 머리 이미지 150x57: 흰 바탕, 왼쪽에 로고와 이름
  'installer-header' = @{ W = 150; H = 57; Body = @"
<div style="width:150px;height:57px;background:#fff;display:flex;align-items:center;gap:9px;padding-left:12px;box-sizing:border-box">
  <img src="$logo" width="34" height="34">
  <span style="font-size:19px;font-weight:700;letter-spacing:-0.02em;color:#14213D">Bium</span>
</div>
"@ }
  # 옆 이미지 164x314: 남색 바탕, 가운데 로고와 이름
  'installer-sidebar' = @{ W = 164; H = 314; Body = @"
<div style="width:164px;height:314px;background:#14213D;display:flex;flex-direction:column;align-items:center;padding-top:88px;box-sizing:border-box">
  <img src="$logo" width="72" height="72">
  <div style="margin-top:18px;font-size:26px;font-weight:700;letter-spacing:-0.02em;color:#fff;line-height:1">Bium</div>
  <div style="margin-top:9px;font-size:16px;font-weight:600;color:#A7F0DF;line-height:1">비움</div>
</div>
"@ }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ('bium-installer-images-' + [Guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
try {
  foreach ($name in $pages.Keys) {
    $p = $pages[$name]
    $html = Join-Path $work "$name.html"
    $png = Join-Path $work "$name.png"
    [IO.File]::WriteAllText($html, "<!doctype html><meta charset=utf-8><style>$style</style>$($p.Body)", (New-Object Text.UTF8Encoding $false))
    $edgeArgs = @('--headless=new', '--disable-gpu', '--hide-scrollbars', "--force-device-scale-factor=$scale", '--disable-lcd-text',
      "--user-data-dir=$work\profile", "--window-size=$($p.W),$($p.H)", '--virtual-time-budget=3000',
      "--screenshot=$png", ([Uri]$html).AbsoluteUri)
    Start-Process $edge -ArgumentList $edgeArgs -Wait -WindowStyle Hidden
    if (-not (Test-Path $png)) { throw "Edge did not write $png" }

    # NSIS는 24비트 BMP를 쓴다. 찍힌 PNG가 더 크면 왼쪽 위 기준으로 자른다.
    $w = $p.W * $scale; $h = $p.H * $scale
    $src = [System.Drawing.Image]::FromFile($png)
    if ($src.Width -lt $w -or $src.Height -lt $h) { throw "$name.png is $($src.Width)x$($src.Height), expected ${w}x${h}" }
    $bmp = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.DrawImage($src, (New-Object System.Drawing.Rectangle 0, 0, $w, $h), (New-Object System.Drawing.Rectangle 0, 0, $w, $h), [System.Drawing.GraphicsUnit]::Pixel)
    $g.Dispose(); $src.Dispose()
    $bmp.Save((Join-Path $here "$name.bmp"), [System.Drawing.Imaging.ImageFormat]::Bmp); $bmp.Dispose()
    "saved $name.bmp"
  }
}
finally {
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
