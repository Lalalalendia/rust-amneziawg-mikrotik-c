#!/usr/bin/env python3
"""Validate the emitted source BOMs against pinned, local official schemas."""
import argparse
import copy
import hashlib
import importlib.metadata
import json
from pathlib import Path

from jsonschema import Draft7Validator, RefResolver

from dependency_composition import git, require, serialize

SPEC_REVISION = "55343ba19dee1785acf1ce9191540d5fd7b590db"
SCHEMA_NAMES = ("bom-1.6.schema.json", "spdx.schema.json", "jsf-0.82.schema.json")
BOM_NAMES = ("product.cdx.json", "repository-audit.cdx.json")
BASE = "http://cyclonedx.org/schema/"


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def reject_remote(uri):
    raise ValueError("Unpinned schema reference: " + uri)


def load_validator(checkout):
    require(git(checkout, "rev-parse", "HEAD").decode().strip() == SPEC_REVISION,
            "Unexpected CycloneDX specification revision")
    schemas = {}
    digests = {}
    for filename in SCHEMA_NAMES:
        path = "schema/" + filename
        source = (checkout / path).read_bytes()
        require(source == git(checkout, "show", "HEAD:" + path),
                "Schema bytes differ from pinned revision")
        schema = json.loads(source)
        require(schema["$id"] == BASE + filename, "Unexpected schema identity")
        Draft7Validator.check_schema(schema)
        schemas[schema["$id"]] = schema
        digests[filename] = sha256(source)
    primary = schemas[BASE + SCHEMA_NAMES[0]]
    resolver = RefResolver.from_schema(
        primary, store=schemas,
        handlers={"http": reject_remote, "https": reject_remote, "file": reject_remote},
    )
    return Draft7Validator(primary, resolver=resolver), digests


def validate_boms(validator, evidence):
    validated = {}
    for name in BOM_NAMES:
        raw = (evidence / name).read_bytes()
        bom = json.loads(raw)
        validator.validate(bom)
        # Negative control on each actual generated document, not a toy schema.
        invalid = copy.deepcopy(bom)
        invalid["bomFormat"] = "not-cyclonedx"
        require(not validator.is_valid(invalid), "Invalid BOM format passed official schema")
        invalid = copy.deepcopy(bom)
        del invalid["specVersion"]
        require(not validator.is_valid(invalid), "Missing specVersion passed official schema")
        validated[name] = sha256(raw)
    return validated


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--schema-checkout", required=True, type=Path)
    parser.add_argument("--evidence", required=True, type=Path)
    args = parser.parse_args()
    output = args.evidence / "schema-validation.json"
    output.unlink(missing_ok=True)
    validator, digests = load_validator(args.schema_checkout.resolve())
    validated = validate_boms(validator, args.evidence)
    report = {
        "schema": "awg-source-bom-schema-validation-v1",
        "specification_revision": SPEC_REVISION,
        "schema_sha256": digests,
        "validator": "python-jsonschema",
        "validator_version": importlib.metadata.version("jsonschema"),
        "validated_bom_sha256": validated,
        "negative_controls": 4,
        "result": "success",
    }
    output.write_text(serialize(report), encoding="utf-8")
    print("Official CycloneDX 1.6 schema: two BOMs and four negative controls SUCCESS")


if __name__ == "__main__":
    main()
