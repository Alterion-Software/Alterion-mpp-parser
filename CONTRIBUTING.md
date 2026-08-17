# Contributing to alterion-mpp-parser

Thanks for your interest. This crate reads an undocumented binary format from
untrusted input, so the bar is high and the rules are firm. Read this in full
before opening anything.

---

## Before you start

Open an issue first. Describe the problem or the change you want to make and
wait for a maintainer to respond before writing any code. Merge requests opened
without a linked issue will be closed without review.

---

## What we want

**Test files above everything else.** The format varies between releases of
Project, and only a limited number of real plans have been tested against. A
`.mpp` that this crate reads wrongly is the single most useful thing you can
contribute. Strip anything confidential first; a plan with the task names
replaced by nonsense is still useful, because the structure is what matters.

Beyond that:

- Bug fixes with the root cause identified, not the symptom patched
- Support for a field that is present in the file and not yet read
- Fuzz findings: any input that panics, hangs, or allocates without bound
- Missing test coverage for behaviour that is already documented

## What we do not want

**Do not open a merge request for:**

- Code copied or transliterated from MPXJ, mpxrust, or any other LGPL or
  GPL-licensed implementation. This crate is Apache-2.0 and independent, and it
  has to stay that way. Format *facts* (an offset, a key, a unit scale) are not
  copyrightable and are welcome; code, structure and naming are not.
- Reformatting, renaming or "tidying" that does not change behaviour
- A new dependency, without discussing it in the issue first
- Support for writing `.mpp`. See the README on why that is a separate problem.

---

## Rules for parser code

These are not style preferences. They are what keeps a malformed file from
becoming a crash.

1. **Never index directly into input.** Use the bounds-checked helpers. Every
   read is against the real length of the stream, not a length the file claims.
2. **Never trust a count or a length from the file.** Clamp it against what is
   actually there.
3. **Return `None`, do not panic.** A field that cannot be read is absent, not
   fatal. The caller decides what to do about a missing value.
4. **No `unwrap` or `expect` on anything derived from input.** In tests, fine.
5. **Explain the offsets.** A magic number with no comment is unreviewable. Say
   what the bytes mean and how you know.

## Tests

Every behavioural change needs a test. Tests are written against synthetic byte
layouts rather than checked-in `.mpp` files, so they document the format as well
as verifying it, and they can be read without a copy of Project.

```
cargo test
cargo clippy --all-targets
```

Both must be clean. Warnings are not acceptable.

---

## Licence

By contributing you agree that your contribution is licensed under Apache-2.0,
and that it is your own work and not derived from a copyleft implementation.
