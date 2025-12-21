#!/usr/bin/env bun
/**
 * Compare two benchmark result files from `seedcrack-portal bench`
 * Usage: bun scripts/bench-compare.ts bench/latest.json bench/base.json
 */

import { readFileSync, existsSync } from "fs";
import { basename } from "path";

interface BenchResult {
  backend: string;
  seeds_per_sec: number;
  seeds_checked: number;
  duration_secs: number;
}

function formatRate(rate: number): string {
  if (rate >= 1_000_000_000) return `${(rate / 1_000_000_000).toFixed(2)}B/s`;
  if (rate >= 1_000_000) return `${(rate / 1_000_000).toFixed(1)}M/s`;
  if (rate >= 1_000) return `${(rate / 1_000).toFixed(1)}K/s`;
  return `${rate}/s`;
}

function formatPercent(ratio: number): string {
  const pct = (ratio - 1) * 100;
  if (pct > 0) return `+${pct.toFixed(1)}%`;
  return `${pct.toFixed(1)}%`;
}

function getSpeedupColor(ratio: number): string {
  if (ratio > 1.02) return "\x1b[32m"; // Green - faster
  if (ratio < 0.98) return "\x1b[31m"; // Red - slower
  return "\x1b[33m"; // Yellow - similar
}

const RESET = "\x1b[0m";
const BOLD = "\x1b[1m";
const DIM = "\x1b[2m";

function loadBenchmark(path: string): BenchResult[] {
  if (!existsSync(path)) {
    console.error(`Error: File not found: ${path}`);
    process.exit(1);
  }
  return JSON.parse(readFileSync(path, "utf-8"));
}

function compareResults(
  aName: string,
  bName: string,
  a: BenchResult,
  b: BenchResult
): { faster: boolean; slower: boolean } {
  const ratio = a.seeds_per_sec / b.seeds_per_sec;
  const color = getSpeedupColor(ratio);

  console.log(`  ${BOLD}${a.backend}${RESET}`);
  console.log(`    ${aName}: ${formatRate(a.seeds_per_sec)}`);
  console.log(`    ${bName}: ${formatRate(b.seeds_per_sec)}`);

  if (ratio > 1.02) {
    console.log(
      `    ${color}${BOLD}${ratio.toFixed(2)}x faster${RESET} ${DIM}(${formatPercent(ratio)})${RESET}`
    );
    return { faster: true, slower: false };
  } else if (ratio < 0.98) {
    console.log(
      `    ${color}${BOLD}${(1 / ratio).toFixed(2)}x slower${RESET} ${DIM}(${formatPercent(ratio)})${RESET}`
    );
    return { faster: false, slower: true };
  } else {
    console.log(`    ${color}No significant change${RESET}`);
    return { faster: false, slower: false };
  }
}

function main() {
  const args = process.argv.slice(2);

  if (args.length < 2) {
    console.log("Usage: bench-compare.ts <file-a> <file-b>");
    console.log("  Compares benchmark results, showing if A is faster/slower than B");
    process.exit(1);
  }

  const [pathA, pathB] = args;
  const nameA = basename(pathA, ".json");
  const nameB = basename(pathB, ".json");

  const dataA = loadBenchmark(pathA);
  const dataB = loadBenchmark(pathB);

  console.log();
  console.log(`${BOLD}Benchmark Comparison${RESET}`);
  console.log(`━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━`);
  console.log(`  Comparing: ${BOLD}${nameA}${RESET} vs ${BOLD}${nameB}${RESET}`);
  console.log();

  let fasterCount = 0;
  let slowerCount = 0;
  const compared = new Set<string>();

  for (const resultA of dataA) {
    const resultB = dataB.find((r) => r.backend === resultA.backend);
    if (resultB) {
      const { faster, slower } = compareResults(nameA, nameB, resultA, resultB);
      if (faster) fasterCount++;
      if (slower) slowerCount++;
      compared.add(resultA.backend);
      console.log();
    }
  }

  // Report unmatched results
  const unmatchedA = dataA.filter((r) => !compared.has(r.backend));
  const unmatchedB = dataB.filter((r) => !compared.has(r.backend));

  if (unmatchedA.length > 0) {
    console.log(`${DIM}Only in ${nameA}:${RESET}`);
    for (const r of unmatchedA) {
      console.log(`  ${r.backend}: ${formatRate(r.seeds_per_sec)}`);
    }
    console.log();
  }

  if (unmatchedB.length > 0) {
    console.log(`${DIM}Only in ${nameB}:${RESET}`);
    for (const r of unmatchedB) {
      console.log(`  ${r.backend}: ${formatRate(r.seeds_per_sec)}`);
    }
    console.log();
  }

  // Summary
  if (compared.size > 0) {
    console.log(`${BOLD}Summary${RESET}`);
    console.log(`━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━`);
    console.log(
      `  \x1b[32m${fasterCount} faster${RESET}, \x1b[31m${slowerCount} slower${RESET}, ${compared.size - fasterCount - slowerCount} unchanged`
    );
    console.log();
  }
}

main();
