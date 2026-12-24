package com.dianping.cat.server.ingest;

import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.logview.LogviewStore;
import com.dianping.cat.server.report.ReportAggregator;
import org.springframework.stereotype.Component;

@Component
public class MessageConsumer {
	private final ReportAggregator aggregator;
	private final LogviewStore logviewStore;

	public MessageConsumer(ReportAggregator aggregator, LogviewStore logviewStore) {
		this.aggregator = aggregator;
		this.logviewStore = logviewStore;
	}

	public void consume(MessageTree tree) {
		aggregator.analyze(tree);
		if (tree.getMessageId() != null && !tree.getMessageId().isEmpty()) {
			logviewStore.store(tree);
		}
	}
}
