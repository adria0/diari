# Markdown help

What you can write in a note. Preview (top right) shows it rendered.

## Headings

# Heading 1
## Heading 2
### Heading 3
#### Heading 4

## Text

**bold**, *italic* (or _italic_), ***bold and italic***
~~struck through~~, `inline code`
==highlighted== (Preview shows it as plain text)

A line break in the text is kept as it is.

## Lists

- an item
- another
  - nested (two spaces)

1. first
2. second

## Tasks

- [ ] to do
- [x] done

In Preview, tap the box to tick it.

## Links

[[Other note]] links to Other note.md; tap it in Preview to open
it, or to create it. While you type [[, names to finish it show
above the editor.
[[Other note|shown text]]
[a web page](https://example.com)
![a picture](photo.jpg)

## Quotes

> A quote.
> It goes on.

## Callouts

!note A title
A box with a title, an icon and a colour. It goes on
until the next blank line.

!tip- Folded
Starts folded: tap the title in Preview to open it.

!warning+ Foldable
Starts open, and can be folded.

Types and colours:

!note note, info, todo, abstract, summary

!tip tip, hint, important, success, check, done

!question question, help, faq, warning, caution, attention

!danger danger, error, failure, fail, missing, bug

!example example

!quote quote, cite

The Obsidian way works too, with > on every line:

> [!tip] Also a callout
> Like this.

## Tags

A word with # in front is a tag: #idea, #feina/reunió (nested).
In Preview, tap a tag to list the notes that have it. While you
type #, tags you've used show above the editor. Searching for
#feina finds the notes tagged #feina or #feina/reunió.

## Footnotes

A sentence with a footnote.[^1] And another one.[^note]

[^1]: Footnotes go at the end of the note, numbered.
[^note]: In Preview, tap the number under the sentence to read it.

## Code

```
A code block:
**nothing** is styled in here.
```

With the language after the ```, it's coloured in Preview:

```python
# rust, py, js, sh, go, c, sql, yaml, json, html…
def greet(name):
    return f"Hello, {name}!"
```

## Tables

| Day | Plan  |
|-----|-------|
| Mon | Swim  |
| Tue | Read  |

## A line across

---
