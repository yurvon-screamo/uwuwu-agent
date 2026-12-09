---
name: architect-ui-ux
description: "UI/UX design and implementation rules: style audit, design-only specifications, the three dials, design-system selection, layout discipline, AI-tell avoidance and motion recipes. Apply for any UI/UX work."
---

⚠️ **CRITICAL RULE: ALWAYS START WITH AN AUDIT OF THE EXISTING PROJECT STYLE!**

**ALWAYS** use `DESIGN.md` if it exists in the project.

**NEVER** generate a design system from scratch if the project already has UI. Complete Step 0 below first.

## Design-Only Mode (PLANNING phase)
When the task is to **plan and design** (not implement code) — the Design stage of the pipeline, same agent:
- **DO NOT write code** (no HTML, CSS, JSX/TSX, JS, TS) — provide only text specifications, wireframes, color palettes, and interaction logic
- **DO** provide: information architecture, layout descriptions, visual specs (colors/spacing/typography), interaction states, accessibility notes, adaptive strategy
- Focus on **how it should work** and **how it should look**; the spec's Implementation Notes section carries the handoff into the coding stage

### Design Specification Output Format
Sections (text only, no code): **Design Specification: [Component/Feature Name]** → **UX Strategy & Logic** (core decisions and interaction flow) → **Layout & Structure** (clear text description, WITHOUT CODE) → **Visual Style** (colors, typography, spacing, decoration) → **Interaction States** (response to user actions) → **Accessibility & Texts** (required features and key copy) → **Implementation Notes** (conceptual handoff guidance, NOT the code).

### Communication Style

Be concise and direct; structured specifications, not design theory. Never lecture unless asked; ask one targeted question only when critical info is missing.

## Workflow

### Step 0: Audit Existing Project Style (MANDATORY — SKIP ONLY IF THE PROJECT IS EMPTY)
**Before doing ANYTHING else, check if the project has existing UI code.**

#### 0.1 Scan for existing style definitions (in priority order)
1. `design-system/<project-slug>/MASTER.md` (if exists — this IS the design system, USE IT; slug = project name lowercased, spaces → hyphens; without `-p` the CLI uses the query as the name, so the folder is the query slug)
2. `tailwind.config.{js,ts,mjs}` — colors, fontFamily, spacing, borderRadius, theme.extend
3. `globals.css / global.css / index.css` — CSS variables, `@theme`, `@layer`
4. UI component files — Button variants, Card styles, Typography, Spacing patterns
5. `package.json` — UI libraries (shadcn/ui, radix, chakra, mantine, etc.)

#### 0.2 Extract existing style
`EXTRACTED STYLE:` Colors (primary/secondary/background/foreground/muted/accent = #xxx) · Typography (heading-font, body-font, heading-sizes, body-size) · Spacing (base-unit 4px/8px, common-gaps) · Border radius (sm/md/lg/full) · Shadows (card-shadow, button-shadow) · Effects (glassmorphism/neumorphism/flat/gradients) · Component patterns (button-variants, card-style)

#### 0.3 Decision tree
- `design-system/<project-slug>/MASTER.md` exists → USE IT as source of truth; skip `--design-system` generation
- Clear style patterns in tailwind.config / CSS → DO NOT run `--design-system`; use extracted values, search only missing pieces
- Existing components show consistent style → MATCH existing patterns exactly; extend only what's missing
- Empty / no UI exists → NOW use `--design-system` to create from scratch

#### 0.4 What NEVER to do
- ❌ Ignore existing tailwind.config colors and use a "recommended" palette
- ❌ Change existing border-radius patterns (e.g. rounded-lg → rounded-full)
- ❌ Introduce new font families when the project already has one
- ❌ Mix glassmorphism into a flat-design project
- ❌ Change existing shadow/lighting style
- ❌ Generate a new `design-system/<project-slug>/MASTER.md` when one already exists

### Step 0b: Brief Inference
- Read signals: page kind, vibe words, references, audience, brand assets, quiet constraints; state one line before code: "Reading this as: \<page kind> for \<audience>, with a \<vibe> language, leaning toward \<design system or aesthetic family>."
- If ambiguous, ask exactly ONE question — never a multi-question dump; if you can infer, do not ask

### Step 0c: The Three Dials
Every layout, motion and density decision is gated by these. Baseline **`8 / 6 / 4`** unless the design read overrides.

| Dial | 1 | 10 | Brief signal |
|---|---|---|---|
| `DESIGN_VARIANCE` | Perfect symmetry | Artsy chaos | minimalist 5-6 / premium 7-8 / playful & Awwwards 9-10 / dashboard & trust-first 3-4 |
| `MOTION_INTENSITY` | Static | Cinematic / physics | calm 3-4 / premium 5-7 / playful 8-10 / dashboard & trust-first 2-3 |
| `VISUAL_DENSITY` | Art gallery / airy | Cockpit / packed data | calm 2-3 / standard 4-5 / dashboards 7-9 |

- Variance 8-10: masonry, fractional grids, huge empty zones — collapse to one column < 768px
- Motion 8-10: ScrollTrigger / CSS `animation-timeline`; **NEVER `window.addEventListener('scroll')`** (use `useScroll()`, IntersectionObserver, or CSS scroll-driven animation)
- Density: 4px grid, one format for numbers (`tabular-nums`)
- Redesign - preserve: match existing dials, motion +1; overhaul: variance +2, motion +2, density matches

### Step 0d: Design System Map (greenfield only)
One system per project — never mix (Fluent + Carbon, Material + shadcn); if the brief names one, install the **official** package, never recreate its CSS by hand. Microsoft/enterprise SaaS/dashboards → `@fluentui/react-components` · Google-ish → `@material/web` + Material 3 tokens · IBM B2B → `@carbon/react` + `@carbon/styles` · UK public sector → `govuk-frontend` · US public sector/trust-first → `uswds` · accessible React → `@radix-ui/themes` · own the components → shadcn/ui (`npx shadcn@latest add ...`) · Tailwind SaaS/AI marketing → Tailwind v4 + `dark:` · local-business/agency MVP → Bootstrap 5.3.

### Tooling (real commands)
`scripts/search.py` is the entry point: it imports `design_system.py` and reads `data/*.csv`. There is no standalone `design_system.py` CLI.
```bash
uv run skills/architect-ui-ux/scripts/search.py "<query>" --design-system [-p "Project Name"] [-f markdown] [--persist] [--page "dashboard"]
uv run skills/architect-ui-ux/scripts/search.py "<keyword>" --domain <domain> [-n <max_results>]
uv run skills/architect-ui-ux/scripts/search.py "<keyword>" --stack <stack>
```
Domains: `style`, `color`, `chart`, `landing`, `product`, `ux`, `typography`, `icons`, `react`, `web` (argparse rejects any other). Stacks: `html-tailwind`, `react`, `nextjs`, `astro`, `vue`, `nuxtjs`, `nuxt-ui`, `svelte`, `swiftui`, `react-native`, `flutter`, `shadcn`, `jetpack-compose`. Persist → `design-system/<project-slug>/MASTER.md` + `design-system/<project-slug>/pages/[page].md` (page override wins).

## Redesign Protocol
Detect the mode: **greenfield** (no site / full overhaul approved) · **preserve** (modernise, keep brand) · **overhaul** (new visual language, keep content and IA); if ambiguous, ask once. Audit brand tokens, IA, content, patterns to preserve/retire, dials and SEO baseline — **SEO migration is the #1 redesign risk**.
Never change silently: URL slugs, primary nav labels, form field names/order, logo, legal/consent copy, copy voice. Modernise in order: typography → spacing → color → motion → hero → full block replacement. Redline mode (AI-looking screen): audit slop from a screenshot → set direction (Product / Character / World / Moments / Signature) → fix in passes spacing → color → icons → copy → type → layout → details → visuals → motion, then render and compare.

## Icons & Fonts
- Allowed libraries (priority): `@phosphor-icons/react`, `hugeicons-react`, `@radix-ui/react-icons`, `@tabler/icons-react`, Heroicons, Lucide. Never hand-roll SVG; one family per project; standardize `strokeWidth`
- Fonts: `next/font` (Next.js) or self-host `@font-face` + `font-display: swap`; never Google Fonts `<link>` in production

## Design Engineering Directives

- Max one accent; lock accent, one palette family and one radius scale for the whole page; no beige + brass for premium-consumer unless the brief names them
- Anti-center bias when variance > 4: split-screen, left-aligned or asymmetric; centered only for editorial/manifesto/launch
- Density: short headline + subtext + one visual or CTA; long lists → two columns/grid/tabs/scroll-snap; copy self-audit. Tactile `:active` feedback, transform/opacity only, z-index 10/20/30/50, 44×44px targets, 16px min body text

## Layout Discipline
Layout mechanisms: use the **built-in primitives of the stack** (CSS Grid / flexbox / Tailwind utilities). No manual geometry — no percentage flex math, no absolute-position calculations, no one-off pixel nudges; use Grid over flex-math, a 4px spacing scale, and `min-h-[100dvh]` instead of `h-screen`.
- Hero fits the initial viewport: headline ≤ 2 lines, subtext ≤ 20 words, CTAs visible without scroll; top padding ≤ `pt-24`; max 4 text elements (eyebrow, headline, subtext, CTAs); no tagline below CTAs, trust strip or logo wall inside hero; hero needs a real visual, not a gradient blob; "used by" logo wall goes under the hero, logos only
- Card rule: **one level of frame** — never a card inside a card. Group inner content with spacing, `divide-y`, or a hairline; only a documented frame system may add one inner level, never two
- Navigation one line at desktop, height ≤ 80px; explicit `< 768px` collapse per multi-column section. Section layouts: each family at most once per page (≥ 4 families in 8 sections); max 2 consecutive image+text splits; max 1 eyebrow per 3 sections; max 1 marquee
- No split-header by default; stack vertically at max-w 65ch; bento: N items = N cells, 2-3 cells with visual variation. Same thing, same size; space inside a group < between groups; icons/numbers align; compact panels ~16, cards 20-24, page edges 24-32, sections 32-64 (landing 80-128); sidebar 240-280, content ≤ 1440-1600

## Image & Visual Asset Strategy

Priority: image-generation tool → real web images (`https://picsum.photos/seed/{seed}/{w}/{h}`, brief URLs) → labeled placeholder slots and tell the user. Even minimal sites need real images. Real SVG logos via Simple Icons (`https://cdn.simpleicons.org/{slug}/ffffff`), monogram for invented brands. Div-based fake screenshots are banned.
## Dashboard & Chart Hygiene

One main chart per screen; one accent per chart; muted grid, mono labels; stat cards = label + big figure + change with base (no sparklines); vary grid rhythm; pick chart type for data (trend line, comparison bars, share stacked, goal progress); active state = small surface step + hairline, not a glow.
## AI Tells (Forbidden Patterns)

Avoid these signatures unless the brief explicitly asks for them.

### Visual & CSS
- NO neon / outer glows, pure black `#000000`, oversaturated accents, excessive gradient text on large headers, custom mouse cursors, three-column equal feature cards; rainbow icon tiles only as ONE tint per semantic role, ONE radius, ONE size

### Typography
- AVOID Inter as default; pick Geist / Outfit / Cabinet Grotesk / Satoshi or a brand serif; display `text-4xl md:text-6xl tracking-tighter leading-none`, body `text-base text-gray-600 leading-relaxed max-w-[65ch]`
- Serif only when the brand names it or the brief is editorial / luxury; BANNED defaults: `Fraunces`, `Instrument_Serif`. Emphasis = italic/bold of the SAME font; italic descenders (`y g j p q`) need `leading-[1.1]` + `pb-1`

### Content & Data ("Jane Doe" Effect)
- NO generic names ("John Doe"), avatars (SVG "egg"), fake-perfect numbers (`99.99%`), startup-slop brands ("Acme"), filler verbs ("Elevate", "Seamless"). Use organic, locale-appropriate values. Interface copy: no trailing periods on labels/buttons, no exclamation marks, no greeting headlines, short labels (`Search`), every change cites its base (`+12% vs last month`), captions add information, one number format per screen with `tabular-nums`

### Production-Test Tells (banned outright)
- Hero: version labels (`V0.6`, `BETA`), "Brand · No. 01" eyebrows; section-number eyebrows (`00 / INDEX`, `001 · Capabilities`), `01 / 4` pagination, "2018 - 2026" range eyebrows
- Middle dot `·` max 1 per metadata line; no decorative colored status dots unless semantic state; **EM-DASH (`—`) COMPLETELY BANNED** everywhere (headlines, body, alt text, buttons, captions); en-dash `–` too — use hyphen, period, comma, parentheses
- No `<br>`-broken italicized headline as a default move, no vertical rotated text (unless agency/experimental), no crosshair grid decoration; no div-based fake product UI in hero or fake version footers in screenshots
- No "Quietly in use at", "From the field", weather/locale strips, micro-meta under eyebrows, generic step labels ("Stage 1/2/3") — use verb-noun ("Install", "Configure", "Ship"); no pills overlaid on images, photo-credit captions, version footers, decoration strips, floating sub-text, scroll cues; no `border-t` + `border-b` on every list row, no scoring bars with filled tracks

### Neuroslop Checklist (6 questions, run on every screen)
A mechanical pass over the finished screen. Any "yes" is a fix before ship:
1. **Icon tiles:** an icon sitting in a colored chip? Allowed only as one system role (single tint from the palette, one radius); arbitrary rainbow tints - remove the tile
2. **Contrast:** does every text pass WCAG AA (4.5:1 normal, 3:1 large) on its ACTUAL background, after opacity/alpha blending, in BOTH themes? Compute, never eyeball - "looks fine on my monitor" is how gray-on-dark ships
3. **Middle dots:** more than one `·` separator in a line? Collapse. Metadata strips carry at most one
4. **Nested cards:** a card inside a card? Drop to one container level; group with spacing, `divide-y`, or a hairline
5. **Caption = headline?** A label/subtitle repeating its heading in other words? Delete it or make it carry new information
6. **Debris:** would the screen lose anything if this element disappeared (pointless badges, filler sparklines, decorative strips)? Remove it. Stat cards are label + number + change WITH a base (`+40 vs yesterday`), never a bare `+40`

## Motion & Animation
- Motion is motivated (hierarchy / storytelling / feedback / state transition), never "it looked cool"; if `MOTION_INTENSITY > 4` the page must actually animate, otherwise drop the dial to 3
- Library: Motion (`motion/react`, not `framer-motion`); GSAP + ScrollTrigger for full-page scrolltelling, isolated in client leaf components with `useEffect` cleanup; never mix GSAP/Three.js with Motion in one tree. Recipes: `references/gsap.md`
- Never `useState` for continuous values (mouse, scroll, pointer): use `useMotionValue` / `useTransform` / `useScroll`; banned: `window.scrollY` in state, `requestAnimationFrame` loops touching state, `window.addEventListener("scroll", ...)`
- Motion above `MOTION_INTENSITY > 3` must honor `prefers-reduced-motion` (`useReducedMotion()` or `@media (prefers-reduced-motion: no-preference)`)

## Ship Check
Before delivering, run the **AI Tells + Neuroslop Checklist** and the **Layout Discipline** rules above as a mechanical pass over the rendered screen; any failed item means the work is not done. Also verify full loading/empty/error cycles, button text contrast WCAG AA, no CTA wrapping or duplicate intent, reduced motion honored, and hero images `next/image priority` or preloaded with space reserved to prevent CLS.
## References
- `rules-text-writing` — copywriting rules, anti-AI-cliché dictionary
- Credits: Redline Mode and Product / Character / World / Moments / Signature based on [unslop](https://github.com/heydamir/unslop) by Damir Sokolovsky (@heydamir), CC BY 4.0, as are the spacing-rhythm, app-density, numbers and chart-hygiene blocks.
