import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatNumber } from "../../lib/format";
import { getSkipped, toErrorInfo, type ErrorInfo, type ScanId, type SkippedPage } from "./api";
import { listErrorKey, skipReasonKey } from "./messages";

const PAGE_SIZE = 100;

/** 읽지 못하고 건너뛴 항목 목록(F-SCAN-5). 펼쳤을 때 처음 요청하고, 이전/다음으로 넘긴다. */
export function SkippedList({ scanId, count }: { scanId: ScanId; count: number }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [open, setOpen] = useState(false);
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState<SkippedPage | null>(null);
  const [error, setError] = useState<ErrorInfo | null>(null);

  useEffect(() => {
    if (!open) return;
    let active = true; // 페이지를 넘긴 뒤 이전 요청이 늦게 오면 버린다.
    getSkipped(scanId, offset, PAGE_SIZE)
      .then((result) => active && (setPage(result), setError(null)))
      .catch((reason) => active && setError(toErrorInfo(reason)));
    return () => {
      active = false;
    };
  }, [open, scanId, offset]);

  const total = page?.total ?? count;
  const to = Math.min(offset + PAGE_SIZE, total);

  return (
    <details className="skipped" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>{t("skipped.title", { n: formatNumber(count, locale) })}</summary>
      {error && <p className="notice">{t(listErrorKey(error.kind))}</p>}
      {page && (
        <>
          <ul>
            {page.items.map((item, index) => (
              <li key={offset + index}>
                <span className="badge">{t(skipReasonKey(item.reason))}</span>{" "}
                <span className="path">{item.path}</span>
                {item.code !== null && <span className="muted"> ({item.code})</span>}
              </li>
            ))}
          </ul>
          {total > PAGE_SIZE && (
            <div className="pager">
              <button type="button" className="btn" disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE_SIZE))}>
                {t("skipped.prev")}
              </button>
              <span className="muted">
                {t("skipped.range", {
                  from: formatNumber(offset + 1, locale),
                  to: formatNumber(to, locale),
                  total: formatNumber(total, locale),
                })}
              </span>
              <button type="button" className="btn" disabled={to >= total} onClick={() => setOffset(offset + PAGE_SIZE)}>
                {t("skipped.next")}
              </button>
            </div>
          )}
        </>
      )}
    </details>
  );
}
