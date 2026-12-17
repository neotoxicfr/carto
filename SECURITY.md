# Security

carto reads code repositories, sometimes written by others. What counts as a vulnerability:

- reading or writing outside the analysed repository and its `.carto/` folder;
- a crash, or runaway memory or time, caused by a crafted file;
- a `carto html` page that runs content from the repository, or loads an outside resource.

Do not open a public issue: use a
[private report](https://github.com/neotoxicfr/carto/security/advisories/new), with what it takes to reproduce it.
Only the latest release gets fixes.
