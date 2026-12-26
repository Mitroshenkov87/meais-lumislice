# Lumislice — build notes

## Scaffold
The initial scaffold (lumislice-core, lumislice-fileformats RLE1 + CBDDLP writer,
lumislice-slice) is a **hand-written bootstrap**. It was written quickly to get a
building, test-passing skeleton in place.

**Status: to be reviewed by an LLM coding assistant.** From this point on, all analysis
and all Lumislice code are produced through an LLM coding assistant. The first
job is a review of this bootstrap. Hand-edited code is not added after this point;
the box only does plumbing (moving files, running cargo, committing).

## License
Licensed under **Apache 2.0-NC** (<https://no-claude.com/>): our own
code is Apache 2.0-NC; third-party open-source components keep their own
licenses. See LICENSE.
