---
name: 'uwuwu Precision Dark'
description: 'Prod-ready developer tool design system for uwuwu AI Agent Pipeline: deep obsidian surfaces, crisp 1px hairline borders, soft mint brand accent, distinct sky-blue secondary and lavender tertiary accents, and Geist + JetBrains Mono typography.'
title: 'uwuwu Precision Dark'
version: 2.3.0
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
  sm: 4px
  DEFAULT: 6px
  md: 6px
  lg: 8px
  xl: 12px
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
Prod-ready dark developer-tool design system for the **uwuwu** AI Agent Pipeline. Built on deep obsidian surfaces (`#0b0d0e`) with an atmospheric dot-matrix grid, subtle scanlines, frosted `1px` hairline cards (`#262b30`), crisp glyphs, high-contrast neutral typography (`#edf0f3` / `#9ca5af`), and restrained soft mint (`#8fd1b5`), sky-blue (`#7eb6f7`), and lavender (`#c4a5f5`) accents.

## Core Principles
1. **Unified App Shell:** Every primary screen shares an identical `48px` (`h-12`) fixed top bar with `bg-surface-container-low/85 backdrop-blur-md border-b border-outline-variant`, the `◈ uwuwu` project switcher on the left, 3-tab Russian navigation (`Доска`, `Цели`, `Расписание`), and primary action buttons on the right (no clock pill, profile icon, or redundant project tags inside cards).
2. **Cyber-Dark Atmosphere:** Screens use a `24px` dot-matrix coordinate grid (`bg-cyber-grid`) with low-opacity mint/blue radial ambient glows and a subtle `pointer-events-none` scanline overlay (`bg-scanlines`).
3. **Sharp Precision Containers & Kinetic Hover Rails:** Columns, cards, inputs, buttons, and modals use crisp 90-degree corners (`0px` radius) with `border border-outline-variant` (reserving `rounded-full` strictly for GitHub-style property/status pills). List cards (`cyber-card`) feature staggered entrance animations and a subtle vertical mint-to-blue gradient accent rail on hover.
4. **Typography, Glyphs & Micro-Glitch:** Page headers pair a monospace tech eyebrow (`⌘`, `◈`, `⟐`) with a `Geist` headline (`.glitch-title` with subtle chromatic clip-path flicker, respecting `prefers-reduced-motion`). Task IDs, cron expressions, timestamps, and counts use `JetBrains Mono`.
5. **Consistent Patterns Across Sections:** List views (`Цели`, `Расписание`) share `max-w-5xl` containers, unified header counters, compact card rows, and icon-only edit/delete actions. All modals share `bg-black/70 backdrop-blur-sm`, `px-6 py-4` headers, `border-t` footers, and `Escape` dismissal.

## Do's and Don'ts
- **Do:** Link `../../tailwind.config.js` after the Tailwind Play CDN script and keep `class="dark"` on `<html>`.
- **Do:** Pair `focus:outline-none` with `focus-visible:ring-2 focus-visible:ring-primary` on all interactive controls.
- **Don't:** Duplicate the active project name (already selected in the top-left switcher) as tags inside task/schedule cards, or use inconsistent modal/list patterns.

## egui rendition notes (#2370)

The live GUI is egui/wasm (`server/ui`), not the CSS prototype these screens were designed in. The atmosphere layers are reproduced natively: the dot-matrix grid, mint/sky radial ambient glows and scanlines are painted under translucent panels (`backdrop.rs`), so they read through cards and the top bar. Two CSS effects have no egui equivalent and are approximated: backdrop blur behind modals (dim overlay plus a near-opaque modal surface instead) and the `.glitch-title` flicker (title is static). The sans font stays Inter in place of Geist (see `server/ui/FONTS.md`); Geist Mono is used as-is. Fields the concept screens omit but the server contract requires are kept and styled in the same system: task Тип/Глубина/Итог at creation, the cron Имя/Проект/Агент/Инструкция fields, goal statuses `open`/`closed` (В работе/Достигнута) instead of the concept's В работе/Активна pair.
