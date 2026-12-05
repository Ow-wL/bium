const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB", "PB"] as const;

/**
 * 바이트 수를 읽기 쉬운 크기로 바꾼다. Windows 파일 탐색기처럼 1024 단위에 KB/MB/GB 표기를 쓴다.
 * 예: formatBytes(1536, "ko") → "1.5 KB"
 */
export function formatBytes(bytes: number, locale: string): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < BYTE_UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  // 작은 값일수록 소수점을 더 보여준다: 1.25 GB, 12.5 GB, 125 GB
  const fractionDigits = unit === 0 ? 0 : value < 10 ? 2 : value < 100 ? 1 : 0;
  const number = new Intl.NumberFormat(locale, { maximumFractionDigits: fractionDigits }).format(value);
  return `${number} ${BYTE_UNITS[unit]}`;
}

/** 0~1 비율을 백분율로. 예: 0.1234 → "12.3%" */
export function formatPercent(ratio: number, locale: string): string {
  return new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 1 }).format(ratio);
}

/** 경과 시간을 "분:초" 또는 "시:분:초"로. 예: 65000ms → "1:05", 3725000ms → "1:02:05" */
export function formatDuration(ms: number): string {
  const totalSeconds = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds)}` : `${minutes}:${pad(seconds)}`;
}

/** 천 단위 구분 기호를 넣는다. 예: 1234567 → "1,234,567" */
export function formatNumber(value: number, locale: string): string {
  return new Intl.NumberFormat(locale).format(value);
}
