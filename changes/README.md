# Changelog fragments

Add one file per PR that needs a release note. Use a unique PR number or
kebab-case slug and a category: `<slug>.<category>.md`. The categories are
`added`, `changed`, `fixed`, `security` and `documentation`.

For example, `123.fixed.md` contains one line of Markdown, without a heading
or bullet marker:

```md
Opening a message no longer clears search results. ([#123](https://github.com/collection-of-things/emc2/pull/123))
```

Do not edit `CHANGELOG.md` for individual changes. See
[release preparation](../CONTRIBUTING.md#changelog-and-release-notes) for
collecting and consuming fragments.
