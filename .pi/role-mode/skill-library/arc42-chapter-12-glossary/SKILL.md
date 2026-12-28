---
name: arc42-chapter-12-glossary
description: Maintain the shared arc42 chapter 12 glossary of domain terms, system-specific meanings, synonyms and abbreviations. Use chapter 8 for how a mechanism works.
---

# Glossary

The CEO maintains domain meanings with user input. The CTO contributes system-specific technical definitions. Check actual usage in the catalog and architecture before changing the shared AsciiDoc table in `docs/architecture/12-glossary/terms.adoc`.

Include terms used elsewhere whose ambiguity, abbreviation or specialized meaning could cause misunderstanding. Skip general industry definitions, unused terms and quotas. Reference an existing authoritative definition rather than duplicating it.

- Sort by preferred term. Define it in one or two sentences without circular references. Distinguish domain and technical meanings; keep business definitions independent of incidental implementation details.
- Identify synonyms and mark the preferred term. For one name with different meanings, name each context rather than treating the concepts as equivalent. Expand abbreviations on first use and include translation references where needed.
- Cross-reference related terms with working AsciiDoc anchors. Check actual usage in the catalog and affected views, especially external actors, building blocks and shared concepts.

Revisit entries when terms, contexts or reported ambiguities change. Seek stakeholder review and ask before redefining an agreed concept. Leave unresolved terminology visibly open.

## Resources

- arc42 Tips: https://docs.arc42.org/section-12/
- Domain-Driven Design: Ubiquitous Language pattern
- Tip 12-1: Take the glossary seriously
- Tip 12-2: Document as table
- Tip 12-3: Add graphical model
- Tip 12-4: Include translations
- Tip 12-5: Keep it compact
- Tip 12-6: Assign ownership
