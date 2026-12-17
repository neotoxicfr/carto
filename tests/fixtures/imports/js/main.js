import { formatDate } from './a.js';
import * as bmod from './b';
const { formatDate: fd2 } = require('./b');

export function main() {
  formatDate(1);
  bmod.formatDate(2);
}

export function second() {
  fd2(3);
}
