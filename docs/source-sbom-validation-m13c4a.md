# M13C4A — independent source BOM schema validation

After successful dependency audit and BOM generation, the same required dependency-security job validates both actual JSON BOMs with the official CycloneDX 1.6 Draft 7 schema and its two referenced schemas. The specification checkout is fixed at the commit corresponding to the 1.6 tag: 55343ba19dee1785acf1ce9191540d5fd7b590db. The validator checks the checkout and exact Git blob bytes; all expected schema references are supplied locally. Unexpected remote schema retrieval fails closed. Each generated document must also fail the official schema after two independent negative mutations.

The resulting schema-validation.json records the specification commit, schema file hashes, actual BOM hashes and validator version. The runner installs Ubuntu's python3-jsonschema package; its package version is recorded rather than claimed to be pinned. This is a CI-only validation dependency, not a product dependency. Structural schema validity is not proof of complete binary membership, archive integrity or license correctness. Failure prevents the dependency-security job from succeeding.

Official source: https://github.com/CycloneDX/specification/tree/55343ba19dee1785acf1ce9191540d5fd7b590db/schema
