import { describe, expect, it } from 'vitest'
import { validOffer } from '../../../packages/web-sdk/data'
import cases from '../../../packages/protocol/v1/data-offers.json'

describe('shared data offer metadata', () => {
  for (const entry of cases) {
    it(entry.name, () => expect(validOffer(entry.offer)).toBe(entry.valid))
  }
})
