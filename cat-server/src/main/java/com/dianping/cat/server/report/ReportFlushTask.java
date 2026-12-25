package com.dianping.cat.server.report;

import jakarta.annotation.PreDestroy;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;

@Component
public class ReportFlushTask {
	private final ReportService reportService;

	public ReportFlushTask(ReportService reportService) {
		this.reportService = reportService;
	}

	@Scheduled(fixedDelayString = "${cat.flush-interval-ms:5000}")
	public void flush() {
		reportService.flush();
	}

	@PreDestroy
	public void stop() {
		reportService.flush();
	}
}
