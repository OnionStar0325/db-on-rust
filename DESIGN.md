# db-on-rust Design System

<!-- design-md:section experience -->
## 1. Experience

<!-- design-md:claim scope kind=product-surface lang=en -->
### Scope

A high-performance multi-DBMS client built on Rust. It connects to Oracle, SQL Server, MySQL/MariaDB, PostgreSQL and SQLite, lets users write and run SQL, and shows results in an editable grid. The UI is a dark IDE-style workspace that always shows which environment (production, staging, development, local) the current connection targets.
<!-- design-md:claim-end -->

<!-- design-md:claim primary-tasks kind=user-outcomes count=6 lang=en -->
### Primary tasks

- Register and connect a data source

- Find schemas, tables, views and routines in the sidebar object tree

- Write, run and cancel queries in the SQL editor with variable binding and auto-completion

- Edit cells in the result grid, review the Dry-Run preview, then apply the change

- Run the same query against several databases in parallel and compare results

- Open JSON/JSONB values in a tree view and explore them
<!-- design-md:claim-end -->

### Design direction

- Low-saturation dark IDE chrome where the editor and grid are the focus

- High-density layout: small text and tight rows so one screen shows a lot of data

- Color only when it carries meaning: accent blue for focus and selection, environment colors for the connection target, status colors for results

### Principles

- Production is impossible to miss: the environment color is always shown on the top tab, the border glow and the status bar

- Show destructive work before it runs: UPDATE/DELETE/DROP against production needs a two-step confirmation, and grid edits go through a Dry-Run diff

- Call database concepts by their names (schema, table, connection, transaction), never a softer abstraction

### Avoid

- Do not use red, orange or green decoratively where they could be mistaken for environment colors

- No gradients, shadowed cards or large padding in the grid and editor areas

- Do not carry the light surfaces or mint action color of the Supabase public website (the reference) into this app's tokens

<!-- design-md:section foundations -->
## 2. Foundations

<!-- design-md:claim foundations kind=rules-or-constraints lang=en -->
### Semantic tokens

- **border.tab-active**: `2px` — Active tab underline thickness
- **color.accent**: `#336fe6` — Focus, selection, active tab underline
- **color.bg**: `#1e1f22` — Main editor and canvas background; active tab background
- **color.border**: `#393b40` — Region borders; scrollbar thumb
- **color.border-strong**: `#4e5157` — Focus border; scrollbar thumb hover
- **color.editor.current-line**: `#26282E` — SQL editor current line highlight
- **color.editor.line-number**: `#4B5059` — SQL editor line numbers
- **color.editor.line-number-active**: `#A1A3AB` — SQL editor active line number
- **color.editor.selection**: `#214283` — SQL editor selection background
- **color.env.development**: `#4CAF50` — Development environment profile color
- **color.env.local**: `#9E9E9E` — Local environment profile color
- **color.env.production**: `#E53935` — Production environment profile color
- **color.env.staging**: `#FFB300` — Staging environment profile color
- **color.error**: `#f75464` — Errors
- **color.grid.added-bg**: `#022c22` — Result grid: background of added rows (used at 30% opacity)
- **color.grid.deleted**: `#f87171` — Result grid: text of rows marked for delete
- **color.grid.deleted-bg**: `#450a0a` — Result grid: background of rows marked for delete (used at 30% opacity)
- **color.grid.edited**: `#fcd34d` — Result grid: text of edited cells; pending Apply SQL text
- **color.grid.edited-bg**: `#451a03` — Result grid: background of edited cells (used at 40% opacity)
- **color.hover**: `#35373c` — Row and button hover background
- **color.icon**: `#aeb3c0` — Default icon color
- **color.key**: `#fbbf24` — Primary key column marker (grid header, sidebar column tree)
- **color.panel**: `#2b2d30` — Sidebar, toolbar, panel and top header background
- **color.success**: `#57965c` — Run button; successful results
- **color.syntax.column**: `#C77DBB` — SQL editor column names
- **color.syntax.comment**: `#7A7E85` — SQL editor comments
- **color.syntax.function**: `#56A8F5` — SQL editor built-in functions followed by an opening parenthesis
- **color.syntax.keyword**: `#CF8E6D` — SQL editor keywords, including word operators such as INNER, OUTER, LEFT, AND, NULL
- **color.syntax.number**: `#2AACB8` — SQL editor numeric literals
- **color.syntax.string**: `#6AAB73` — SQL editor string literals
- **color.syntax.table**: `#BCBEC4` — SQL editor schema names, table names, table aliases and dot qualifiers such as A1 in A1.DEPT_ID
- **color.syntax.text**: `#BCBEC4` — SQL editor default text, operators, delimiters
- **color.syntax.variable**: `#D5B778` — SQL editor bind variables (:name, $name, $1)
- **color.text**: `#dfe1e5` — Primary text
- **color.text-muted**: `#9ba0a8` — Secondary text
- **color.warning**: `#f78a2e` — Warnings
- **radius.scrollbar**: `3px` — Scrollbar thumb corner radius
- **size.scrollbar**: `7px` — Scrollbar thickness

### Contrast pairs

- color.text on color.bg: minimum 4.5:1
- color.text on color.panel: minimum 4.5:1
- color.text-muted on color.bg: minimum 4.5:1
- color.icon on color.panel: minimum 4.5:1
- color.error on color.bg: minimum 4.5:1
- color.warning on color.bg: minimum 4.5:1
- color.success on color.bg: minimum 4.5:1
- color.text-muted on color.panel: minimum 4.5:1

### Reduced motion

Required.

### Foundation rules

- Use colors only through the Tailwind theme jb.* keys (frontend/tailwind.config.js); do not hard-code new hex values in components

- Environment colors (color.env.*) mark the connection target only; do not mix them with the success/warning/error status colors

- Dark is the only theme. No light theme tokens are defined

- Database type icons, folder icons and routine icons use color.icon; search-match highlights use a color.accent tint (no decorative red, orange or green)

- Result grid change states use color.grid.* tokens and primary key markers use color.key; other status text uses color.error, color.warning or color.success
<!-- design-md:claim-end -->

<!-- design-md:section typography-assets -->
## 3. Typography & Assets

### Type roles

| Role | Usage | Family | Size |
|---|---|---|---|
| ui | UI text: menus, tabs, tree, buttons, modals | -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif |  |
| code | SQL editor, grid cell values, JSON view | "JetBrains Mono", Consolas, Menlo, monospace |  |
| ui-xs | Default size for dense UI: tree nodes, grid headers, status bar | ui | 10px–11px |
| ui-sm | Buttons, inputs, modal body | ui | 12px |

### Assets

| Asset | Kind | Source status | License status | Source |
|---|---|---|---|---|
| app-icon | icon | project-owned | not-required | frontend/src/assets/app-icon.svg |
| lucide-react | icon | licensed-sourced | verified | npm lucide-react (ISC) |

### Rules

- No web fonts are bundled; use the system font stacks

- Grid cells and row numbers that need aligned digits use the code family

- JetBrains Mono in the code family is referenced by name only, not bundled; where it is not installed the stack falls back to Consolas or Menlo

<!-- design-md:section components-states -->
## 4. Components & States

### Component: tab

**Semantics:** Editor tab. The active tab uses the color.bg background with a 2px color.accent underline (.jb-tab-active)

- Anatomy: Environment color indicator, Title, Close button
- States: default, hover, focus-visible, loading, active
- Token references: color.panel, color.bg, color.accent, color.hover, border.tab-active

- Interaction kind: interactive

#### State applicability

| State | Applicability | Reason |
|---|---|---|
| default | applicable |  |
| hover | applicable |  |
| focus-visible | applicable |  |
| disabled | not-applicable | An open tab is always selectable |
| loading | applicable |  |
| error | not-applicable | Query errors are shown in the result panel, not on the tab |
| success | not-applicable | Execution success is shown in the result panel and status bar |

### Component: object-tree

**Semantics:** Connection, schema and object tree in the sidebar. Folders start collapsed

- Anatomy: Expand arrow, Object icon, Name, Search/filter input
- States: default, hover, focus-visible, loading, error, collapsed, expanded, selected
- Token references: color.panel, color.hover, color.icon, color.text

- Interaction kind: interactive

#### State applicability

| State | Applicability | Reason |
|---|---|---|
| default | applicable |  |
| hover | applicable |  |
| focus-visible | applicable |  |
| disabled | not-applicable | Tree nodes are never disabled |
| loading | applicable |  |
| error | applicable |  |
| success | not-applicable | A successful node load needs no indicator; the child nodes appear |

### Component: result-grid

**Semantics:** Query result grid. Tracks edited, added and deleted cells and opens a Dry-Run preview before Apply

- Anatomy: Row number, Column header, Cell, Change marker
- States: default, hover, focus-visible, disabled, loading, error, success, selected, dirty, empty
- Token references: color.bg, color.border, color.text, color.hover, color.accent

- Interaction kind: interactive

#### State applicability

| State | Applicability | Reason |
|---|---|---|
| default | applicable |  |
| hover | applicable |  |
| focus-visible | applicable |  |
| disabled | applicable |  |
| loading | applicable |  |
| error | applicable |  |
| success | applicable |  |

### Component: button

**Semantics:** Toolbar and modal buttons. run executes a query; danger confirms an apply against production. Labels on color.success (run) and color.error (danger) fills use color.bg; labels on color.accent fills are white

- Anatomy: Icon, Label
- Variants: primary, run, danger, ghost
- States: default, hover, focus-visible, disabled, loading
- Token references: color.accent, color.success, color.error, color.hover, color.bg

- Interaction kind: interactive

#### State applicability

| State | Applicability | Reason |
|---|---|---|
| default | applicable |  |
| hover | applicable |  |
| focus-visible | applicable |  |
| disabled | applicable |  |
| loading | applicable |  |
| error | not-applicable | Errors are shown in the result panel or message dialog, not on the button |
| success | not-applicable | Success is shown in the result panel |

### Component: confirm-dialog

**Semantics:** ApplyModal and MessageDialog. Destructive DML/DDL against production requires a two-step confirmation

- Anatomy: Title, Target environment, SQL or diff to run, Cancel, Confirm
- States: default, hover, focus-visible, disabled, loading, error, success, open, confirming
- Token references: color.panel, color.border, color.env.production, color.error

- Interaction kind: interactive

#### State applicability

| State | Applicability | Reason |
|---|---|---|
| default | applicable |  |
| hover | applicable |  |
| focus-visible | applicable |  |
| disabled | applicable |  |
| loading | applicable |  |
| error | applicable |  |
| success | applicable |  |

### Component: status-bar

**Semantics:** Bottom status bar. Always shows the environment color of the current connection

- Anatomy: Environment color indicator, Connection name, Elapsed time and row count
- States: default
- Token references: color.panel, color.text-muted, color.env.local, color.env.development, color.env.staging, color.env.production

- Interaction kind: non-interactive
- Interaction reason: Display only

### Rules

- Modals enter with the msgIn keyframe (4px rise, 0.98 scale)

- New components follow the jb.* class patterns of the existing components under frontend/src/components

<!-- design-md:section layout-platforms -->
## 5. Layout & Platforms

### Responsive constraints

- Minimum supported width: 320px
- Reflow target: 200% zoom

### Layout rules

- IDE split layout: sidebar on the left, tabbed editor with a result panel below it in the center, right panel, status bar along the bottom

- Panel boundaries are resizable with ResizeHandle

- Text is not selectable by default (user-select: none); only areas that need copying, such as the editor and grid values, allow selection

### Platform: desktop

- Windows, macOS (Intel and Apple Silicon) and Linux native builds share the same web frontend

### Platform: web

- The web build served by db-server uses the same UI

<!-- design-md:section content-locales -->
## 6. Content & Locales

### Voice

- Short, direct technical terms

- Confirmation copy for risky actions names the target environment and the action to be run

### Terminology

| Term | Preferred form |
|---|---|
| Apply | 적용 (ko) |
| Connection | 커넥션 (ko) |
| Data Source | 데이터 소스 (ko) |
| Dry-Run | Dry-Run (kept in English in ko) |

### Locale: ko (supported)

- Strings live in frontend/src/i18n/locales/ko.ts

### Locale: en (supported)

- Strings live in frontend/src/i18n/locales/en.ts

<!-- design-md:section governance -->
## 7. Governance

<!-- design-md:claim authority kind=project-system lang=en -->
### Authority

This document is the project design contract for the declared scope.
<!-- design-md:claim-end -->

<!-- design-md:claim application-priority order=prompt-fact,repository-fact,system-contract,reference-inspiration lang=en -->
### Application priority

1. Direct user instructions for the requested scope.
2. Repository facts.
3. This system contract.
4. Reference inspiration.
<!-- design-md:claim-end -->

<!-- design-md:claim unknowns policy=absent-at-smallest-unresolved-boundary lang=en -->
### Unknowns

Omit only the smallest unresolved value or group. Do not replace it with a plausible default.
<!-- design-md:claim-end -->

<!-- design-md:claim changes policy=review-record-validate-before-adoption lang=en -->
### Changes

Record, review, and validate changes before adoption.
<!-- design-md:claim-end -->

### Project priority details

1. Values that actually exist in the repository (tailwind.config.js, index.css, components)

2. This DESIGN.md

3. The reference (Supabase) informs direction only and is never the source of a value

### Additional change rules

- Change colors and fonts in tailwind.config.js and in this design system together

- Contrast fixes adopted: color.text-muted #9ba0a8 (5.25:1 on color.panel, 4.53:1 on color.hover), color.accent #336fe6 (white text 4.61:1), color.bg labels on color.success and color.error fills. color.error and color.success used as text on color.panel stay below 4.5:1 (4.21:1, 3.89:1); a text-safe status color is an open decision

- README describes the Local environment as blue, but the code (DataSourceModal.tsx) uses grey #9E9E9E. This system follows the code

- The 320px width / 200% reflow target is a contract requirement; the current IDE layout has not been verified at that width

- SQL editor syntax colors (color.syntax.*, color.editor.*) follow the DataGrip default Dark scheme. color.syntax.comment #7A7E85 is 4.04:1 on color.bg, below 4.5:1; it keeps the DataGrip value

### Decision provenance

- /foundations/tokens/color.bg — repository-fact; value: {"$description":"Main editor and canvas background; active tab background","$type":"color","$value":"#1e1f22"}; evidence: frontend/tailwind.config.js, frontend/src/index.css
- /foundations/tokens/color.env.local — repository-fact; value: {"$description":"Local environment profile color","$type":"color","$value":"#9E9E9E"}; evidence: frontend/src/components/DataSourceModal.tsx, README.md
- /foundations/tokens/color.light-theme — unresolved; evidence: frontend/tailwind.config.js
