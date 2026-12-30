// Blocking, same-origin bootstrap. Apply local preferences before Vue or the
// first paint. Only validated choices and six-digit sRGB values reach CSS.
(() => {
  const root = document.documentElement
  const system = matchMedia('(prefers-color-scheme: dark)')
  const themeKey = 'remotedesk.theme'
  const styleKey = 'remotedesk.appearance'
  const normalize = value => value === 'light' || value === 'dark' ? value : 'system'
  const style = value => ({
    density: value?.density === 'compact' || value?.density === 'roomy' ? value.density : 'normal',
    accent: typeof value?.accent === 'string' && /^#[0-9a-f]{6}$/i.test(value.accent) ? value.accent.toLowerCase() : '',
  })
  function parse(raw) {
    try { return style(JSON.parse(raw)) } catch { return style(null) }
  }
  function read(key) {
    try { return localStorage.getItem(key) } catch { root.dataset.storage = 'temporary' }
  }
  function save(key, value) {
    try { localStorage.setItem(key, value) } catch { root.dataset.storage = 'temporary' }
  }

  // WCAG relative luminance. Test rounded sRGB values, never a rounded ratio.
  const channels = hex => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16))
  function luminance(hex) {
    const [r, g, b] = channels(hex).map(v => {
      const x = v / 255
      return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4
    })
    return 0.2126 * r + 0.7152 * g + 0.0722 * b
  }
  function contrast(a, b) {
    const x = luminance(a), y = luminance(b)
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05)
  }
  function mix(a, b, p) {
    const end = channels(b)
    return '#' + channels(a).map((v, i) =>
      Math.round(v + (end[i] - v) * p).toString(16).padStart(2, '0')).join('')
  }

  let theme = normalize(read(themeKey))
  let appearance = parse(read(styleKey))
  function apply() {
    const dark = theme === 'system' ? system.matches : theme === 'dark'
    const { accent, density } = appearance
    const white = '#ffffff', black = '#000000'
    const base = dark ? '#141c29' : white
    const edge = dark ? white : black
    const seed = accent || (dark ? '#435bd1' : '#3952c8')
    const highlight = mix(base, seed, dark ? 0.14 : 0.10)
    // These are the highest-luminance dark and lowest-luminance light
    // surfaces where accent text and outlines appear, including hover.
    const surfaces = [base, highlight, dark ? '#29364b' : '#e4ebfc']
    const minimum = color => Math.min(...surfaces.map(bg => contrast(color, bg)))
    function readable(color, threshold) {
      if (minimum(color) >= threshold) return color
      let low = 0, high = 1
      for (let i = 0; i < 12; i++) {
        const mid = (low + high) / 2
        if (minimum(mix(color, edge, mid)) >= threshold) high = mid
        else low = mid
      }
      return mix(color, edge, high)
    }
    const ink = readable(accent || (dark ? '#a3b4ff' : '#3048b8'), 4.5)
    const fill = readable(seed, 3)
    const foreground = contrast(fill, white) >= 4.5 ? white : black
    const next = mix(fill, foreground === black ? white : black, 0.12)
    const hover = minimum(next) >= 3 ? next : fill
    const css = root.style
    css.setProperty('--accent', ink)
    css.setProperty('--accent-fill', fill)
    css.setProperty('--accent-on', foreground)
    css.setProperty('--accent-hover', hover)
    css.setProperty('--highlight', highlight)
    const ratio = n => String(Math.floor(n * 100) / 100)
    Object.assign(root.dataset, {
      theme, palette: dark ? 'dark' : 'light', density, accent, ink, fill,
      inkContrast: ratio(minimum(ink)), buttonContrast: ratio(contrast(fill, foreground)),
    })
    document.querySelector('meta[name="theme-color"]').content = dark ? '#0c111b' : '#f3f6fb'
  }
  apply()
  system.addEventListener('change', () => { if (theme === 'system') apply() })
  window.addEventListener('storage', event => {
    if (event.key === themeKey || event.key === null) theme = normalize(event.newValue)
    if (event.key === styleKey || event.key === null) appearance = parse(event.newValue)
    if (event.key === null || event.key === themeKey || event.key === styleKey) apply()
  })
  window.addEventListener('remotedesk-theme', event => {
    theme = normalize(event.detail)
    save(themeKey, theme)
    apply()
  })
  window.addEventListener('remotedesk-appearance', event => {
    appearance = style(event.detail)
    save(styleKey, JSON.stringify(appearance))
    apply()
  })
})()
