import { FolderOpen, Layers3, PanelLeftClose, PanelLeftOpen } from "lucide-react";
import { databaseMeta, databaseName } from "./DatabaseLabel";
import { DatabaseFilter } from "./DatabaseFilter";
import { ErrorState, SkeletonBlock, SkeletonState } from "./States";
import { motion } from "motion/react";
import { SelectionIndicator, SelectionMotion } from "./SelectionMotion";

export type Classification = {
  databaseField: string;
  categoryField?: string;
  categoryLabel?: string;
};

export type Facets = { total: number; items: Array<Record<string, string | number>> };

export function CategoryNavigation({ classification, data, loading, error, retry, database, category, categoryOptions = [], hideEmptyCategories = false, onChange, collapsed = false, onToggle }: {
  classification: Classification;
  data?: Facets;
  loading: boolean;
  error: boolean;
  retry: () => void;
  database: string;
  category: string;
  categoryOptions?: string[];
  hideEmptyCategories?: boolean;
  onChange: (database: string, category: string) => void;
  collapsed?: boolean;
  onToggle?: () => void;
}) {
  database = databaseName(database);
  const { databaseField, categoryField, categoryLabel } = classification;
  const databaseCounts = new Map<string, number>();
  const categoryCounts = new Map<string, number>();
  for (const row of data?.items ?? []) {
    const db = databaseName(String(row[databaseField] ?? ""));
    const count = Number(row.count);
    if (db) databaseCounts.set(db, (databaseCounts.get(db) ?? 0) + count);
    if (categoryField && (!database || db === database)) {
      const name = String(row[categoryField] ?? "");
      if (name) categoryCounts.set(name, (categoryCounts.get(name) ?? 0) + count);
    }
  }
  const databaseNames = [...new Set([...Object.keys(databaseMeta), ...databaseCounts.keys(), database].filter(Boolean))];
  const categoryTotal = database ? databaseCounts.get(database) ?? 0 : data?.total ?? 0;
  const categories = [...new Set([...categoryOptions, ...(categoryField ? (data?.items ?? []).map((row) => String(row[categoryField] ?? "")) : []), category].filter(Boolean))]
    .filter((name) => !hideEmptyCategories || (categoryCounts.get(name) ?? 0) > 0);
  return <SelectionMotion><motion.section layoutScroll className={`panel library-categories${collapsed ? " collapsed" : ""}`} aria-label="分类浏览">
    <div className="library-categories-heading">
      {!collapsed && <h2><Layers3 size={16} />分类浏览</h2>}
      {onToggle && <button className="icon-button" type="button" aria-label={collapsed ? "展开分类浏览" : "收起分类浏览"} title={collapsed ? "展开分类浏览" : "收起分类浏览"} aria-expanded={!collapsed} onClick={onToggle}>{collapsed ? <PanelLeftOpen size={17} /> : <PanelLeftClose size={17} />}</button>}
    </div>
    {collapsed ? <span className="library-categories-caption" aria-hidden="true">分类</span> : <>
    <div role="group" aria-label="数据库分类">
      <DatabaseFilter value={database} names={databaseNames} counts={databaseCounts} total={data?.total ?? 0} onChange={(value) => onChange(value, "")} />
    </div>
    {loading && <SkeletonState label="正在读取分类" className="skeleton-categories">{Array.from({ length: 3 }, (_, index) => <SkeletonBlock key={index} />)}</SkeletonState>}
    {error && <ErrorState message="分类加载失败" retry={retry} />}
    {categoryField && <div className="category-filter-row" role="group" aria-label={categoryLabel}>
      <span className="category-filter-label"><FolderOpen size={15} />{categoryLabel}</span>
      <div className="category-filter-options">
        <button className="category-filter" type="button" aria-pressed={!category} onClick={() => onChange(database, "")}>{!category && <SelectionIndicator className="category-active-indicator" />}<strong>全部</strong><span className="category-filter-count">{categoryTotal}</span></button>
        {categories.map((name) => <button className="category-filter" key={name} type="button" title={name} aria-pressed={category === name} onClick={() => onChange(database, name)}>{category === name && <SelectionIndicator className="category-active-indicator" />}<strong>{name}</strong><span className="category-filter-count">{categoryCounts.get(name) ?? 0}</span></button>)}
      </div>
    </div>}
    </>}
  </motion.section></SelectionMotion>;
}
