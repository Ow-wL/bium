import { memo, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { hierarchy, treemap, treemapSquarify, type HierarchyRectangularNode } from "d3-hierarchy";
import { formatBytes, formatNumber, formatPercent } from "../../lib/format";
import { FILE_CATEGORIES, type NodeId, type Treemap, type TreemapItem } from "./api";
import { listErrorKey } from "./messages";
import type { TreemapState } from "./useTreemap";

/** 펼친 폴더의 이름 줄 높이(px). 폴더 칸이 이보다 충분히 클 때만 둔다. */
const HEADER = 24;
/** 이보다 작은 칸은 그리지 않는다(보이지도 않고 누를 수도 없다). 항목은 목록에서 찾을 수 있다. */
const MIN_BOX = 3;
/** 이름표를 넣는 최소 칸 크기(px). 이보다 좁으면 "N…"처럼 잘린 글자만 남아 오히려 복잡해 보인다. */
const LABEL_MIN_WIDTH = 56;
const LABEL_MIN_HEIGHT = 24;
/** 크기·비율까지 두 줄로 넣는 최소 높이(px). */
const SIZE_MIN_HEIGHT = 42;

/** 펼친 폴더 칸에 이름 줄을 둘 만큼 큰지. 배치(위 여백)와 그리기(이름 표시)가 같은 기준을 쓴다. */
function hasHeader(width: number, height: number): boolean {
  return height >= HEADER + 28 && width >= 80;
}

/** d3-hierarchy에 넘기는 나무 모양. 루트(item = null)는 지금 폴더다. */
interface Datum {
  item: TreemapItem | null;
  children: Datum[];
  /** 한 줄짜리 폴더 사슬을 합친 칸의 표시 이름(예: "2022 › Community"). 없으면 항목 이름. */
  label?: string;
  /**
   * 펼친 폴더에 이름 줄 자리를 남겼는지. 배치할 때 정해 두고 그릴 때 그대로 쓴다.
   * 그릴 때 다시 판단하면 반올림 전후 크기가 달라 경계에서 어긋나, 자리 없는 이름이 자식 칸 뒤로 비친다.
   */
  header?: boolean;
}

type Box = HierarchyRectangularNode<Datum>;

/** 칸에 표시할 이름. "나머지"는 개수, 합친 사슬은 이어 붙인 이름. */
function boxName(datum: Datum, t: TFunction, locale: string): string {
  const item = datum.item!;
  if (item.kind === "rest") return t("viz.restLabel", { n: formatNumber(item.restCount, locale) });
  return datum.label ?? item.name;
}

/**
 * 하위 폴더 하나만 든 폴더(크기가 같다)는 그 하위 폴더와 한 칸으로 합친다.
 * 합치지 않으면 "18 > Community > …"처럼 같은 크기의 이름 줄이 겹겹이 쌓여 공간만 차지한다.
 * 합친 칸은 가장 안쪽 폴더를 가리킨다(누르면 그 폴더로 들어간다).
 */
function compact(datum: Datum): Datum {
  let node = datum;
  const names = [node.item!.name];
  while (node.item!.kind === "dir" && node.children.length === 1 && node.children[0].item!.kind === "dir") {
    node = node.children[0];
    names.push(node.item!.name);
  }
  return {
    item: node.item,
    children: node.children.map(compact),
    label: names.length > 1 ? names.join(" › ") : undefined,
  };
}

/**
 * 평평한 응답을 나무로 묶고 squarify로 배치한다.
 * 배치 가중치는 말단 칸(펼치지 않은 폴더, 파일, "나머지")에만 준다. 펼친 폴더의 크기는 자식 칸들의 합으로 정해진다.
 * 펼친 폴더의 크기까지 더하면 같은 용량을 두 번 세게 된다.
 */
function layout(data: Treemap, width: number, height: number): Box[] {
  const nodes: Datum[] = data.items.map((item) => ({ item, children: [] }));
  const topLevel: Datum[] = [];
  data.items.forEach((item, index) => (item.parent === null ? topLevel : nodes[item.parent].children).push(nodes[index]));
  const root: Datum = { item: null, children: topLevel.map(compact) };

  const tree = hierarchy(root, (d) => (d.children.length > 0 ? d.children : undefined))
    .sum((d) => (d.item && d.children.length === 0 ? d.item.size : 0))
    .sort((a, b) => (b.value ?? 0) - (a.value ?? 0));

  // 펼친 폴더는 위에 이름 줄을 두고 둘레를 조금 띄운다. 폴더 칸이 작으면 이름 줄 없이 테두리만 남긴다.
  const edge = (node: Box) => (node.depth === 0 ? 0 : 3);
  const top = (node: Box) => {
    if (node.depth === 0) return 0;
    node.data.header = hasHeader(node.x1 - node.x0, node.y1 - node.y0);
    return node.data.header ? HEADER : 3;
  };

  return treemap<Datum>()
    .tile(treemapSquarify)
    .size([width, height])
    // 맨 위 칸 사이는 조금 더 띄워 큰 덩어리가 먼저 보이게 한다.
    .paddingInner((node) => (node.depth === 0 ? 3 : 2))
    .paddingTop(top)
    .paddingRight(edge)
    .paddingBottom(edge)
    .paddingLeft(edge)
    .round(true)(tree)
    .descendants()
    .filter((box) => box.depth > 0 && box.x1 - box.x0 >= MIN_BOX && box.y1 - box.y0 >= MIN_BOX);
}

interface TreemapViewProps {
  /** 카드 맨 위에 둘 내용(위치 표시줄). */
  header?: React.ReactNode;
  state: TreemapState;
  selectedId: NodeId | null;
  onOpenFolder: (id: NodeId) => void;
  onSelect: (item: TreemapItem) => void;
}

/**
 * 지금 폴더의 용량을 트리맵으로 보여 준다(F-VIZ-1 ~ 5).
 * 폴더 칸을 누르면 들어가고, 파일 칸을 누르면 선택한다. 같은 일은 아래 목록에서도 키보드로 할 수 있어서,
 * 그림 자체는 화면 읽기 프로그램에서 숨긴다(aria-hidden).
 */
export function TreemapView({ header, state, selectedId, onOpenFolder, onSelect }: TreemapViewProps) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const areaRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [hover, setHover] = useState<{ index: number; x: number; y: number } | null>(null);

  useEffect(() => {
    const element = areaRef.current;
    if (!element) return;
    const update = () => setSize({ width: element.clientWidth, height: element.clientHeight });
    const observer = new ResizeObserver(update);
    observer.observe(element);
    update();
    return () => observer.disconnect();
  }, []);

  const { data, error } = state;
  // 창 크기가 바뀌면 같은 데이터로 다시 배치만 한다(다시 요청하지 않는다).
  const boxes = useMemo(
    () => (data && size.width > 0 && size.height > 0 && data.folder.size > 0 ? layout(data, size.width, size.height) : []),
    [data, size.width, size.height],
  );
  // 칸들은 데이터나 크기가 바뀔 때만 다시 만든다. 마우스 올림과 선택 테두리는 위에 따로 겹쳐 그린다.
  const folderSize = data?.folder.size ?? 0;
  const drawn = useMemo(
    () => <Boxes boxes={boxes} folderSize={folderSize} locale={locale} />,
    [boxes, folderSize, locale],
  );

  const indexOf = (target: EventTarget) => {
    const element = (target as HTMLElement).closest<HTMLElement>("[data-i]");
    return element ? Number(element.dataset.i) : null;
  };
  const boxAt = (index: number | null) => (index === null ? undefined : boxes[index]);

  function handleClick(event: React.MouseEvent) {
    const item = boxAt(indexOf(event.target))?.data.item;
    if (!item || item.id === null) return; // "나머지" 칸
    if (item.kind === "dir") onOpenFolder(item.id);
    else onSelect(item);
  }

  function handleMove(event: React.MouseEvent<HTMLDivElement>) {
    const index = indexOf(event.target);
    if (index === null) {
      setHover(null);
      return;
    }
    const rect = event.currentTarget.getBoundingClientRect();
    setHover({ index, x: event.clientX - rect.left, y: event.clientY - rect.top });
  }

  const hovered = boxAt(hover?.index ?? null);
  const selected = selectedId === null ? undefined : boxes.find((box) => box.data.item?.id === selectedId);

  let message: string | null = null;
  if (error) message = t(listErrorKey(error.kind));
  else if (!data) message = t("viz.loading");
  else if (data.folder.size === 0) message = t("viz.empty");

  return (
    <div className="card treemap-card">
      {header}
      {/* 안내 문구(불러오는 중, 빈 폴더, 오류)는 그림 영역 한가운데에 겹쳐 둔다. 그림 영역은 aria-hidden이라 문구는 그 밖의 형제로 둔다. */}
      <div className="treemap-stage">
        <div
          ref={areaRef}
          className="treemap-area"
          aria-hidden="true"
          onClick={handleClick}
          onMouseMove={handleMove}
          onMouseLeave={() => setHover(null)}
        >
          {message === null && drawn}
          {selected && <Outline box={selected} className="treemap-selected" />}
          {hovered && <Outline box={hovered} className="treemap-hover" />}
          {hovered && hover && data && (
            <Tooltip box={hovered} data={data} x={hover.x} y={hover.y} width={size.width} height={size.height} />
          )}
        </div>
        {message !== null && (
          <p className={error ? "notice treemap-message" : "muted treemap-message"} role={error ? "alert" : "status"}>
            {message}
          </p>
        )}
      </div>
      <Legend />
    </div>
  );
}

/** 칸들. 데이터나 크기가 바뀔 때만 다시 그린다. */
const Boxes = memo(function Boxes({ boxes, folderSize, locale }: { boxes: Box[]; folderSize: number; locale: string }) {
  const { t } = useTranslation();
  return (
    <>
      {boxes.map((box, index) => {
        const item = box.data.item!;
        const width = box.x1 - box.x0;
        const height = box.y1 - box.y0;
        const open = item.kind === "dir" && box.children !== undefined;
        // 지금 폴더 바로 아래 칸은 글자를 더 크게 쓴다(한눈에 보이는 큰 덩어리).
        const top = box.depth === 1 ? " is-top" : "";
        // 작은 칸은 모서리를 거의 각지게 한다. 둥글게 두면 알약처럼 보여 오히려 어수선하다.
        const tiny = Math.min(width, height) < 16 ? " is-tiny" : "";
        const className = `tm-box ${open ? "is-open" : fillClass(item)}${top}${tiny}`;
        // 글자는 읽을 수 있을 만큼 큰 칸에만 넣는다. 펼친 폴더는 이름 줄이 있을 때만.
        const showLabel = open ? box.data.header === true : width >= LABEL_MIN_WIDTH && height >= LABEL_MIN_HEIGHT;
        const showSize = open || (height >= SIZE_MIN_HEIGHT && width >= LABEL_MIN_WIDTH);
        const share = folderSize > 0 ? ` · ${formatPercent(item.size / folderSize, locale)}` : "";
        return (
          <div key={index} data-i={index} className={className} style={{ left: box.x0, top: box.y0, width, height }}>
            {showLabel && (
              <span className="tm-label">
                <span className="tm-name">{boxName(box.data, t, locale)}</span>
                {showSize && (
                  <span className="tm-size">
                    {formatBytes(item.size, locale)}
                    {share}
                  </span>
                )}
              </span>
            )}
          </div>
        );
      })}
    </>
  );
});

function Outline({ box, className }: { box: Box; className: string }) {
  return (
    <div
      className={className}
      style={{ left: box.x0, top: box.y0, width: box.x1 - box.x0, height: box.y1 - box.y0 }}
    />
  );
}

/** 마우스를 올린 칸의 이름, 종류, 크기, 지금 폴더 대비·전체 대비 비율(F-VIZ-3). */
function Tooltip({ box, data, x, y, width, height }: { box: Box; data: Treemap; x: number; y: number; width: number; height: number }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const item = box.data.item!;
  const share = (denominator: number) => (denominator > 0 ? formatPercent(item.size / denominator, locale) : "—");

  // 마우스 오른쪽 아래에 두되, 영역을 넘으면 반대쪽으로 옮긴다.
  const TIP_W = 260;
  const TIP_H = 140;
  const left = x + 14 + TIP_W > width ? Math.max(0, x - 14 - TIP_W) : x + 14;
  const top = y + 14 + TIP_H > height ? Math.max(0, y - 14 - TIP_H) : y + 14;

  return (
    <div className="treemap-tooltip" style={{ left, top, maxWidth: TIP_W }}>
      <strong className="tip-name">{boxName(box.data, t, locale)}</strong>
      <span className="tip-kind">
        <span className={`swatch ${fillClass(item)}`} aria-hidden="true" />
        {kindLabel(item, t)}
        {item.kind === "dir" && ` · ${t("scan.fileCount")} ${formatNumber(item.fileCount, locale)}`}
      </span>
      <span className="tip-size">{formatBytes(item.size, locale)}</span>
      <span className="tip-share">
        {t("viz.ofFolder", { percent: share(data.folder.size) })} · {t("viz.ofTotal", { percent: share(data.totalSize) })}
      </span>
      {item.incomplete && <span className="badge">{t("list.badgeIncomplete")}</span>}
      {/* 누르면 무엇이 되는지는 누르기 직전(마우스를 올렸을 때)에 알려 준다. 묶음 칸은 누를 수 없다. */}
      {item.kind !== "rest" && (
        <span className="tip-action">{item.kind === "dir" ? t("viz.clickToOpen") : t("viz.clickToSelect")}</span>
      )}
    </div>
  );
}

type TFunction = ReturnType<typeof useTranslation>["t"];

/** 칸·견본의 채움 색 클래스. 펼친 폴더는 그리기에서 따로 정한다. */
function fillClass(item: Pick<TreemapItem, "kind" | "category">): string {
  if (item.kind === "rest") return "is-rest";
  if (item.kind === "dir") return "is-folder";
  return `cat-${item.category ?? "other"}`;
}

/** 칸 종류 이름. 색만으로 구분하지 않도록 툴팁과 선택 정보에 글자로도 쓴다. */
export function kindLabel(item: { kind: TreemapItem["kind"]; category: TreemapItem["category"] }, t: TFunction): string {
  switch (item.kind) {
    case "dir":
      return t("viz.folder");
    case "link":
      return t("viz.link");
    case "rest":
      return t("viz.rest");
    default:
      return t(`viz.categories.${item.category ?? "other"}`);
  }
}

/** 색 범례(F-VIZ-4). */
function Legend() {
  const { t } = useTranslation();
  return (
    <ul className="treemap-legend" aria-label={t("viz.legend")}>
      {FILE_CATEGORIES.map((category) => (
        <li key={category}>
          <span className={`swatch cat-${category}`} aria-hidden="true" />
          {t(`viz.categories.${category}`)}
        </li>
      ))}
      <li>
        <span className="swatch is-folder" aria-hidden="true" />
        {t("viz.folder")}
      </li>
      <li>
        <span className="swatch is-rest" aria-hidden="true" />
        {t("viz.rest")}
      </li>
    </ul>
  );
}
