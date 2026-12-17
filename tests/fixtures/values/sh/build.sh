#!/usr/bin/env bash
stage_fetch() {
  echo fetch
}

for s in fetch; do
  "stage_$s"
done
