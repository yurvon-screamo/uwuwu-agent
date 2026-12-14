---
name: 'uwuwu Precision Dark'
description: 'Prod-ready developer tool design system for uwuwu AI Agent Pipeline: deep obsidian surfaces, crisp 1px hairline borders, soft mint brand accent, distinct sky-blue secondary and lavender tertiary accents, and Geist + JetBrains Mono typography.'
title: 'uwuwu Precision Dark'
version: 2.4.0
colors:
  primary: '#8fd1b5'
  on-primary: '#082419'
  primary-container: '#8fd1b5'
  on-primary-container: '#082419'
  secondary: '#7eb6f7'
  on-secondary: '#081d36'
  secondary-container: '#192a40'
  on-secondary-container: '#c2ddff'
  tertiary: '#c4a5f5'
  on-tertiary: '#201038'
  surface: '#0b0d0e'
  background: '#0b0d0e'
  on-surface: '#edf0f3'
  on-background: '#edf0f3'
  on-surface-variant: '#9ca5af'
  surface-dim: '#0b0d0e'
  surface-bright: '#262c31'
  surface-container-lowest: '#070809'
  surface-container-low: '#111416'
  surface-container: '#161a1d'
  surface-container-high: '#1e2327'
  surface-container-highest: '#262c31'
  outline: '#7a848e'
  outline-variant: '#262b30'
  border: '#262b30'
  error: '#f87171'
  on-error: '#2b0909'
  success: '#4ade80'
  on-success: '#052e16'
typography:
  display-lg:
    fontFamily: 'Geist'
    fontSize: 36px
    fontWeight: 600
    lineHeight: 1.2
  headline-lg:
    fontFamily: 'Geist'
    fontSize: 24px
    fontWeight: 600
    lineHeight: 1.25
  headline-md:
    fontFamily: 'Geist'
    fontSize: 18px
    fontWeight: 600
    lineHeight: 1.3
  headline-sm:
    fontFamily: 'Geist'
    fontSize: 15px
    fontWeight: 600
    lineHeight: 1.35
  body-lg:
    fontFamily: 'Geist'
    fontSize: 15px
    fontWeight: 400
    lineHeight: 1.55
  body-md:
    fontFamily: 'Geist'
    fontSize: 14px
    fontWeight: 400
    lineHeight: 1.5
  body-sm:
    fontFamily: 'Geist'
    fontSize: 12px
    fontWeight: 400
    lineHeight: 1.45
  label-lg:
    fontFamily: 'JetBrains Mono'
    fontSize: 13px
    fontWeight: 500
    lineHeight: 1.4
  label-md:
    fontFamily: 'JetBrains Mono'
    fontSize: 11px
    fontWeight: 500
    lineHeight: 1.4
  label-sm:
    fontFamily: 'JetBrains Mono'
    fontSize: 10px
    fontWeight: 500
    lineHeight: 1.35
rounded:
  sm: 3px
  DEFAULT: 4px
  md: 4px
  lg: 4px
  xl: 6px
  full: 9999px
spacing:
  unit: 4px
  space-xs: 4px
  space-sm: 8px
  space-md: 16px
  space-lg: 24px
  space-xl: 32px
  gutter: 16px
  gutter-desktop: 24px
  margin: 16px
  margin-tablet: 24px
  margin-desktop: 32px
---

# uwuwu Precision Dark — Design System

## Overview
Prod-ready dark developer-tool design system for the **uwuwu** AI Agent Pipeline. Built on deep obsidian surfaces (`#0b0d0e`) with soft blurred gradient-glass orbs in mint (`#8fd1b5`), sky-blue (`#7eb6f7`), and lavender (`#c4a5f5`), frosted `1px` hairline cards (`#262b30`), crisp glyphs, and high-contrast neutral typography (`#edf0f3` / `#9ca5af`).

## Core Principles
1. **Unified Dual-Level App Shell:** Every primary screen shares a `48px` (`h-12`) fixed top bar on desktop (`bg-surface-container-low/85 backdrop-blur-md border-b border-outline-variant`) and an unclipped 2-row or scrollable bar on mobile (`390px`), with no clock pill or profile icon:
   - **Project Shell:** `◈ uwuwu` project switcher on the left (containing project list plus navigation to `Все проекты`, `Устройства`, `Опыт`, `OAuth клиенты`, and `Выйти`), 4 project tabs (`Доска`, `Цели`, `Расписание`, `Документация`), and primary action buttons on the right.
   - **Global / Account Shell:** `◈ uwuwu` brand on the left, 4 account tabs (`Проекты`, `Устройства`, `Опыт`, `OAuth клиенты`), and `Выйти` on the right.
2. **Gradient-Glass Orb Atmosphere:** Screens share a unified `fixed inset-0 pointer-events-none overflow-hidden z-0` ambient layer with large soft-blurred color halos (`bg-primary/10`, `bg-secondary/10`, `bg-tertiary/10`) and frosted radial-gradient spheres (`.glass-orb-1`, `.glass-orb-2`, `.glass-orb-3`) with feathered edges — no scanlines or coordinate grids.
3. **Unified Slight-Radius Rectangular Containers & Kinetic Hover Rails:** Columns, cards, inputs, buttons, modals, and property/status tags share a unified rectangular geometry with slight `3px`–`4px` corner rounding (`rounded-sm` / `rounded`) and `border border-outline-variant` (reserving `rounded-full` strictly for ambient background orbs and tiny indicator dots). List cards (`cyber-card`) feature staggered entrance animations and a subtle vertical mint-to-blue gradient accent rail on hover.
4. **Typography, Glyphs & Micro-Glitch:** Page headers pair a monospace tech eyebrow (`⌘`, `◈`, `⟐` in `text-on-surface-variant` for contrast) with a `Geist` headline (`.glitch-title` with subtle chromatic clip-path flicker, respecting `prefers-reduced-motion`). Task IDs, cron expressions, timestamps, and counts use `JetBrains Mono` (`monospace` fallback).
5. **Consistent Patterns Across Sections:** List views (`Цели`, `Расписание`) and `Документация` share `max-w-5xl` containers and unified header eyebrows. `Документация` and `Опыт` use a collapsible nested folder tree (`СТРУКТУРА`) with always-visible `+` creation controls (accessible on both desktop and mobile) and inline editing in the right-hand viewer. Modals in other sections share `bg-black/70 backdrop-blur-sm`, `px-6 py-4` headers, `border-t` footers, and `Escape` dismissal.

## Do's and Don'ts
- **Do:** Link `../../tailwind.config.js` after the Tailwind Play CDN script and keep `class="dark"` on `<html>`.
- **Do:** Pair `focus:outline-none` with `focus-visible:ring-2 focus-visible:ring-primary` on all interactive controls, and set `color-scheme: dark` for native controls.
- **Don't:** Duplicate the active project name (already selected in the top-left switcher) as tags inside task/schedule cards, or re-introduce scanlines/dot-grids over the unified orb background.
