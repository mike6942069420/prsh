-- Makes the man page from README.md (package.nix runs pandoc with it): what only makes sense on
-- GitHub goes, `**Term:** text` lists and two-column tables become man's tagged paragraphs, `##`
-- headings its sections, and NAME comes first.

-- Sections about getting, measuring or building prsh, not using it.
local skip = {
  ["Installation"] = true,
  ["Performance"] = true, -- dated numbers
  ["Project status"] = true,
  ["Building from source"] = true,
}

function Image() return {} end

-- A web link keeps its address, which a man page can't hide behind the text.
function Link(link)
  if link.target:match("^https?://") then
    return link.content .. { pandoc.Space(), pandoc.Str("<" .. link.target .. ">") }
  end
  return link.content
end

-- A list whose items all start with a bold term.
function BulletList(list)
  local items = {}
  for _, item in ipairs(list.content) do
    local first = item[1]
    if not (first and first.content and first.content[1] and first.content[1].t == "Strong") then
      return nil
    end
    local term = first.content[1].content
    local last = term[#term]
    if last.t == "Str" then last.text = last.text:gsub(":$", "") end
    local rest = pandoc.Inlines({ table.unpack(first.content, 2) })
    while rest[1] and rest[1].t == "Space" do rest:remove(1) end
    local blocks = { pandoc.Plain(rest), table.unpack(item, 2) }
    table.insert(items, { pandoc.Inlines(term), { blocks } })
  end
  return pandoc.DefinitionList(items)
end

-- In a table cell, GitHub reads `\|` as `|`, also in code, where pandoc keeps the `\`.
function Code(code)
  code.text = code.text:gsub("\\|", "|")
  return code
end

-- The syntax table: its header row goes.
function Table(tbl)
  local items = {}
  for _, row in ipairs(tbl.bodies[1].body) do
    local cells = row.cells
    table.insert(items, { pandoc.utils.blocks_to_inlines(cells[1].contents), { cells[2].contents } })
  end
  return pandoc.DefinitionList(items)
end

function Pandoc(doc)
  local blocks = {
    pandoc.RawBlock("man", ".ds AD l\n.nr HY 0"), -- aligned left, no hyphenation: code stays whole
    pandoc.Header(1, "NAME"),
    pandoc.Para("prsh - a shell with Python as its language"),
    pandoc.Header(1, "DESCRIPTION"),
  }
  local skipping = false
  for _, b in ipairs(doc.blocks) do
    if b.t == "Header" then b.level = b.level - 1 end
    if b.t == "Header" and b.level == 1 then
      skipping = skip[pandoc.utils.stringify(b)]
      b = b:walk({ Str = function(s) return pandoc.Str(s.text:upper()) end })
    end
    if not skipping then table.insert(blocks, b) end
  end
  doc.blocks = blocks
  return doc
end
