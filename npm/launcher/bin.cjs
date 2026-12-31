#!/usr/bin/env node
const { spawnSync } = require("node:child_process");
const { adapterPath } = require("./index.cjs");

const { error, signal, status } = spawnSync(
  adapterPath,
  process.argv.slice(2),
  {
    stdio: "inherit",
    windowsHide: true,
  },
);
if (error) throw error;
if (signal) process.kill(process.pid, signal);
process.exitCode = status ?? 1;
