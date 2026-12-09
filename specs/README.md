# Edition-Specific Specifications

Kian Rust and Kian TypeScript maintain independent internal specifications.

This directory is **not** a shared specification layer and must not become a source of mandatory contracts, generated code, shared schemas, or implementation instructions for both editions.

Edition-specific specifications belong inside the relevant edition's own area and are owned, versioned, reviewed, and evolved independently.

The only product-level comparison is whether each edition can deliver equivalent externally observable results for agreed user workflows. That comparison must not force shared internals or shared test infrastructure.

If this directory is retained, it is for repository navigation only. It must not be imported as a dependency by either edition.
