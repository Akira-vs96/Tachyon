#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';

const rawArg = process.argv[2];
if (!rawArg) {
  console.error('Usage: node scripts/sync-version.mjs <version-or-tag>');
  process.exit(1);
}

const version = rawArg.replace(/^refs\/tags\//, '').replace(/^v/, '').trim();
if (!/^\d+\.\d+\.\d+([-.][0-9A-Za-z.]+)?$/.test(version)) {
  console.error(`Invalid semver version: "${rawArg}" -> "${version}"`);
  process.exit(1);
}

const rootDir = process.cwd();

function updateCargoToml(relPath) {
  const fullPath = path.join(rootDir, relPath);
  const content = fs.readFileSync(fullPath, 'utf8');
  const sectionRegex = /(\[workspace\.package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m;
  if (!sectionRegex.test(content)) {
    throw new Error(`Could not find [workspace.package] version in ${relPath}`);
  }
  const updated = content.replace(sectionRegex, `$1${version}$3`);
  fs.writeFileSync(fullPath, updated, 'utf8');
  console.log(`Updated ${relPath} -> ${version}`);
}

function updateJsonVersion(relPath, updateLockRoot = false) {
  const fullPath = path.join(rootDir, relPath);
  if (!fs.existsSync(fullPath)) {
    if (updateLockRoot) return;
    throw new Error(`Missing required file: ${relPath}`);
  }
  const data = JSON.parse(fs.readFileSync(fullPath, 'utf8'));
  if (typeof data.version !== 'string') {
    throw new Error(`Missing top-level string "version" in ${relPath}`);
  }
  data.version = version;
  if (updateLockRoot && data.packages && data.packages[''] && typeof data.packages[''].version === 'string') {
    data.packages[''].version = version;
  }
  fs.writeFileSync(fullPath, `${JSON.stringify(data, null, 2)}\n`, 'utf8');
  console.log(`Updated ${relPath} -> ${version}`);
}

updateCargoToml('Cargo.toml');
updateJsonVersion('crates/app-gui/tauri.conf.json');
updateJsonVersion('ui/package.json');
updateJsonVersion('ui/package-lock.json', true);
