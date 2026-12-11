import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { formatBytes, formatNumber } from "../../lib/format";
import { MAX_TARGETS, type BlockReason } from "./api";
import { blockText } from "./messages";

/**
 * 체크한 파일 줄(설계 8장): "N개 선택 · 크기" + "선택 해제" + "휴지통으로 보내기".
 * 체크한 것이 있을 때만 보인다. 선택은 그 목록 안에서만 유지한다.
 */
export function CheckedBar({
  count,
  size,
  busy,
  onClear,
  onSend,
}: {
  count: number;
  size: number;
  busy: boolean;
  onClear: () => void;
  onSend: () => void;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  if (count === 0) return null;
  const tooMany = count > MAX_TARGETS;

  return (
    <div className="checked-bar" role="region" aria-label={t("del.bar.label")}>
      <span className="checked-count">
        {t("del.bar.count", { n: formatNumber(count, locale), size: formatBytes(size, locale) })}
      </span>
      {tooMany && (
        <span role="alert" className="selection-error">
          {t("del.bar.tooMany", { n: formatNumber(MAX_TARGETS, locale) })}
        </span>
      )}
      <div className="checked-actions">
        <button type="button" className="btn" onClick={onClear} disabled={busy}>
          {t("del.bar.clear")}
        </button>
        <button type="button" className="btn btn-primary" onClick={onSend} disabled={busy || tooMany}>
          {t("del.bar.send")}
        </button>
      </div>
    </div>
  );
}

/** 행을 체크할 수 없는 이유(없으면 null). 폴더·링크는 종류로, 파일은 Rust가 붙인 표시로 막는다. */
export function cannotCheckReason(
  t: TFunction,
  kind: "dir" | "file" | "link",
  block: BlockReason | undefined,
): string | null {
  if (kind === "dir") return t("del.folderNotSupported");
  if (kind === "link") return t("del.linkNotSupported");
  return block ? blockText(t, block) : null;
}

/** 행의 체크 상자. 막힌 행은 비활성으로 두고 이유를 툴팁과 접근성 이름으로 알린다(F-DEL-3). */
export function RowCheck({
  name,
  checked,
  reason,
  onToggle,
}: {
  name: string;
  checked: boolean;
  reason: string | null;
  onToggle: () => void;
}) {
  const { t } = useTranslation();
  const why = reason ? t("del.cannotSelect", { reason }) : undefined;
  return (
    <span className="row-check" title={why}>
      <input
        type="checkbox"
        checked={checked}
        disabled={reason !== null}
        // 막힌 이유는 툴팁만으로는 키보드·화면 읽기 사용자에게 닿지 않으므로 이름에도 붙인다.
        aria-label={why ? `${t("del.checkLabel", { name })}. ${why}` : t("del.checkLabel", { name })}
        onClick={(e) => e.stopPropagation()}
        onDoubleClick={(e) => e.stopPropagation()}
        onChange={onToggle}
      />
    </span>
  );
}
