#!/usr/bin/env node
// uwu-text-scan.mjs — скан текста перед записью четырьмя проверками клаузы
// AGENTS.md (uwuwu#2316): три регэкспа клаузы дословно плюс явная проверка
// U+FFFD (категория So проходит разрешающий класс первого регэкспа, поэтому
// без четвёртой проверки символ замены доходил до тел задач, true-washing#2162).
//
// Контракт:
//   node scripts/uwu-text-scan.mjs [--strict] [file]
//   - вход: файл или stdin (без аргумента); без зависимостей, нужен только node.
//   - исключения по умолчанию: кодовые спаны (одно- и многострочные), фенсы
//     на тройных бэктиках и тильдах, строки таблиц с ведущей вертикальной
//     чертой (вся строка таблицы, не только примеры — широта осознанная,
//     принята пакетом санкции владельца по #2316; --strict исключения снимает
//     и ловит глитч в прозе обычной таблицы). Строка таблицы без ведущей
//     черты исключением не является — принятый остаток, запиннен фикстурой
//     теста (uwuwu#2316 ревью-раунд 1).
//   - находка: "<path>:<строка>:<колонка> U+XXXX" (колонка — по кодпоинтам,
//     пары стыка — обоими кодпоинтами); для стыка латиницы и кириллицы — пара.
//   - коды возврата: 0 — чисто; 1 — находки; 2 — ошибка входа/аргументов.
import { readFileSync } from "node:fs";

const RULES = [
  {
    name: "foreign-script",
    re: /[^\p{Script=Cyrillic}\p{Script=Latin}\p{N}\p{P}\p{S}\p{Z}\p{M}\p{Cf}\s]/gu,
  },
  { name: "fullwidth", re: /[\u3000-\u303f\uff00-\uffef]/g },
  { name: "script-junction", re: /(?:[A-Za-z][А-Яа-яЁё]|[А-Яа-яЁё][A-Za-z])/g },
  { name: "replacement-char", re: /\uFFFD/g },
];

function usage(stream) {
  stream.write(
    "usage: node scripts/uwu-text-scan.mjs [--strict] [file]\n" +
      "  без file читает stdin; --strict снимает исключения (кодовые спаны, фенсы, строки таблиц)\n" +
      "  exit: 0 чисто, 1 находки, 2 ошибка входа\n",
  );
}

const args = process.argv.slice(2);
let strict = false;
let file = null;
for (const a of args) {
  if (a === "--strict") {
    strict = true;
  } else if (a === "-h" || a === "--help") {
    usage(process.stdout);
    process.exit(0);
  } else if (a.startsWith("-")) {
    process.stderr.write(`uwu-text-scan: неизвестный аргумент ${a}\n`);
    usage(process.stderr);
    process.exit(2);
  } else if (file === null) {
    file = a;
  } else {
    process.stderr.write(`uwu-text-scan: лишний аргумент ${a}\n`);
    usage(process.stderr);
    process.exit(2);
  }
}

let text;
let label;
if (file === null) {
  label = "<stdin>";
  try {
    text = readFileSync(0, "utf8");
  } catch (e) {
    process.stderr.write(`uwu-text-scan: stdin не читается: ${e.message}\n`);
    process.exit(2);
  }
} else {
  label = file;
  try {
    text = readFileSync(file, "utf8");
  } catch (e) {
    process.stderr.write(`uwu-text-scan: ${file}: ${e.message}\n`);
    process.exit(2);
  }
}

// Маскирование исключений: каждый кодпоинт заменяется пробелом (число
// кодпоинтов и переносы строк сохраняются, колонки находок не едут — в том
// числе после астральных символов внутри маскируемого куска).
function maskSpanLine(line, state) {
  let masked = "";
  for (const ch of line) {
    if (ch === "`") {
      state.inSpan = !state.inSpan;
      masked += " ";
    } else {
      masked += state.inSpan ? " " : ch;
    }
  }
  return masked;
}

function mask(src) {
  const blank = (s) => " ".repeat([...s].length);
  const state = { inSpan: false };
  let inFence = false;
  const out = [];
  for (const line of src.split("\n")) {
    const trimmed = line.trimStart();
    if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
      inFence = !inFence;
      state.inSpan = false;
      out.push(blank(line));
    } else if (inFence || trimmed.startsWith("|")) {
      out.push(blank(line));
    } else {
      out.push(maskSpanLine(line, state));
    }
  }
  return out.join("\n");
}

const scanned = strict ? text : mask(text);
const findings = [];

function locate(index) {
  const before = scanned.slice(0, index);
  const line = before.split("\n").length;
  const lineStart = before.lastIndexOf("\n") + 1;
  const col = [...scanned.slice(lineStart, index)].length + 1;
  return { line, col };
}

function cp(ch) {
  return "U+" + ch.codePointAt(0).toString(16).toUpperCase().padStart(4, "0");
}

for (const rule of RULES) {
  rule.re.lastIndex = 0;
  let m = rule.re.exec(scanned);
  while (m !== null) {
    const hit = m[0];
    const { line, col } = locate(m.index);
    const points = [...hit].map(cp).join("-");
    findings.push({ line, col, index: m.index, text: `${label}:${line}:${col} ${points} ${rule.name}` });
    if (hit.length === 0) rule.re.lastIndex += 1;
    m = rule.re.exec(scanned);
  }
}

findings.sort((a, b) => a.line - b.line || a.col - b.col || a.index - b.index);
for (const f of findings) process.stdout.write(f.text + "\n");
process.exit(findings.length > 0 ? 1 : 0);
