package kr.airis.app.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kr.airis.core.DelegateJob
import kr.airis.core.delegateSummary

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DelegateJobsLine(load: suspend () -> List<DelegateJob>) {
    var jobs by remember { mutableStateOf(emptyList<DelegateJob>()) }
    var open by remember { mutableStateOf(false) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    val currentLoad by rememberUpdatedState(load)
    LaunchedEffect(Unit) {
        ProcessLifecycleOwner.get().lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                jobs = try {
                    currentLoad()
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    emptyList()
                }
                now = System.currentTimeMillis()
                delay(3000)
            }
        }
    }
    if (jobs.isNotEmpty()) {
        TextButton(onClick = { open = true }, modifier = Modifier.fillMaxWidth()) {
            Text(delegateSummary(jobs), style = MaterialTheme.typography.labelMedium)
        }
    }
    if (open) {
        ModalBottomSheet(onDismissRequest = { open = false }) {
            Text("Delegate agents", Modifier.padding(16.dp), style = MaterialTheme.typography.titleMedium)
            if (jobs.isEmpty()) Text("No active jobs", Modifier.padding(16.dp))
            LazyColumn(Modifier.heightIn(max = 400.dp)) {
                items(jobs, key = { it.id }) { job ->
                    Column(Modifier.fillMaxWidth().padding(16.dp)) {
                        Text(job.task_id)
                        Text("${job.agent} · ${job.state} · ${job.elapsed(now)}", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }
    }
}
