package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EngineOfferTest {
    private val option = listOf(ModelOption("opus", "Opus"))

    @Test fun beforeTheModelsListOnlyClaudeAndCodexAreOffered() {
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX), offeredEngines(emptyMap()))
    }

    @Test fun grokIsOfferedOnlyWhenTheServerListsIt() {
        val withoutGrok: ModelCatalog = mapOf(Engine.CLAUDE to option, Engine.CODEX to emptyList())
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX), offeredEngines(withoutGrok))
        val withGrok: ModelCatalog = withoutGrok + (Engine.GROK to option)
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX, Engine.GROK), offeredEngines(withGrok))
    }

    @Test fun parsedCatalogWithoutGrokOffersNoGrok() {
        val models = parseModels("""{"claude":[{"id":"opus","label":"Opus"}],"codex":[]}""")
        assertFalse(Engine.GROK in offeredEngines(models))
        assertTrue(Engine.CLAUDE in offeredEngines(models))
    }

    @Test fun defaultEngineFallsBackFromGrokToClaude() {
        val all = listOf(Engine.CLAUDE, Engine.CODEX, Engine.GROK)
        assertEquals(Engine.GROK, defaultEngine(Engine.GROK, all))
        assertEquals(Engine.CLAUDE, defaultEngine(Engine.GROK, listOf(Engine.CLAUDE, Engine.CODEX)))
        assertEquals(Engine.CODEX, defaultEngine(Engine.GROK, listOf(Engine.CODEX)))
        assertEquals(Engine.CLAUDE, defaultEngine(Engine.CLAUDE, listOf(Engine.CLAUDE, Engine.CODEX)))
    }
}
