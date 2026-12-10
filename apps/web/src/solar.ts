export type SolarIcon = 'profile' | 'refresh' | 'monitor' | 'viewer' | 'diagnostics' | 'add' | 'shield' | 'trash' | 'close' | 'logout' | 'download' | 'camera' | 'stop' | 'maximize' | 'minimize' | 'keyboard' | 'up' | 'down' | 'link' | 'mouse' | 'chevron' | 'copy' | 'check' | 'file-check' | 'chart' | 'settings' | 'text'

// Repository-owned, inspected SVG assets from 480 Design, CC BY 4.0.
const icons = import.meta.glob<string>('./assets/solar/*.svg', { eager: true, import: 'default', query: '?raw' })
export const solar = (icon: SolarIcon) => icons[`./assets/solar/${icon}.svg`]
