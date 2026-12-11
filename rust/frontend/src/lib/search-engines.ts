export const searchEngines = [
  ["google", "Google"],
  ["bing", "Bing"],
  ["baidu", "百度"],
  ["duckduckgo", "DuckDuckGo"],
] as const

export type SearchEngine = (typeof searchEngines)[number][0]
