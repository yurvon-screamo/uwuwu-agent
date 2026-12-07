---
name: engineer-playwright
description: Playwright test rules in TypeScript. Apply when writing Playwright tests.
---

# Playwright

> Base: `engineer-typescript`, `rules-clean-code`.

- ALWAYS `async/await`; never `.then()`.
- Auto-waiting only; never `waitForTimeout`.
- User-facing locators: `getByRole`, `getByText`, `getByLabel`; `data-testid` last; no CSS/XPath.
- Web-first assertions: `await expect(locator).toBeVisible()`.
- Independent tests; Page Object Model with fixtures.

Stack: Playwright Test, TypeScript 5+, Node LTS. Workflow: `tsc --noEmit` (type errors), `npm run lint` (style + Playwright rules), parallel run.
