# M13C2 — source-level CycloneDX inventory

The dependency security job emits two deterministic CycloneDX 1.6 JSON documents after successful audit and composition reconciliation: product.cdx.json and repository-audit.cdx.json. Their components and dependency edges describe the complete locked source inventory, not the contents of a linked executable. The developer scanner has its own BOM; its dependencies are not added to the product BOM. Each document records the revision and exact input digests. Registry package checksums refer to the declared registry archives. A property distinguishes metadata-resolved packages from lock-only entries. The graph deliberately describes the locked dependency graph.

Seven offline controls verify scope separation, root and graph identities, deterministic ordering, digests and rejection of corrupt evidence. No new Rust or Python packages are needed for generation. The document structure follows CycloneDX 1.6; independent official JSON schema validation remains a release acceptance requirement. Serial number and timestamp are omitted rather than inventing volatile evidence. This does not claim binary composition, signed provenance, an independently verified archive digest, or reproducible binaries. Target-specific build evidence and validation remain subsequent M13C work.

Specification: https://cyclonedx.org/docs/1.6/json/
