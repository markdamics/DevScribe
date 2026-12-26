# Lantern

A small static site generator. Write **Markdown**, get a website.

See also the [[Reading list]] and the [[2026-12-01|kick-off notes]]. #project

## This week

- [x] Sort pages by title
- [x] Read titles from front matter
- [ ] Skip drafts when building
- [ ] Render pages in parallel
- [ ] Write the getting started guide

## How a build works

```mermaid
flowchart LR
    A[content/*.md] --> B[Parse front matter]
    B --> C{Draft?}
    C -- no --> D[Render HTML]
    C -- yes --> E[Skip]
    D --> F[public/]
```

## Themes

| Theme | Style | Status |
| --- | --- | --- |
| Paper | Light, serif | Done |
| Harbor | Dark, wide | In review |
| Field | Compact | Planned |

> Keep the output plain enough to read with styles turned off.

```rust
let site = Site::load(&root)?;
println!("Built {} pages", site.build()?);
```
