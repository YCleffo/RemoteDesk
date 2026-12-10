<script setup lang="ts">
import { solar, type SolarIcon } from '../solar'

defineProps<{ name: SolarIcon }>()
</script>

<template><span class="solar-icon" aria-hidden="true" v-html="solar(name)" /></template>
