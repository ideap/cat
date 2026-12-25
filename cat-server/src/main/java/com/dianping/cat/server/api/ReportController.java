package com.dianping.cat.server.api;

import com.dianping.cat.server.common.Response;
import com.dianping.cat.server.common.ResponseUtils;
import com.dianping.cat.server.ingest.TcpMessageServer;
import com.dianping.cat.server.report.ReportService;
import org.springframework.format.annotation.DateTimeFormat;
import org.springframework.security.access.prepost.PreAuthorize;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RequestParam;
import org.springframework.web.bind.annotation.RestController;

import java.time.LocalDateTime;
import java.time.temporal.ChronoUnit;
import java.util.LinkedHashMap;
import java.util.Map;

@RestController
@RequestMapping("/api")
public class ReportController {
	private final ReportService reportService;
	private final TcpMessageServer tcpMessageServer;

	public ReportController(ReportService reportService, TcpMessageServer tcpMessageServer) {
		this.reportService = reportService;
		this.tcpMessageServer = tcpMessageServer;
	}

	@GetMapping("/overview")
	@PreAuthorize("@ss.hasPermission('report:overview:query')")
	public Response<Map<String, Object>> overview(@RequestParam(value = "period", required = false) @DateTimeFormat(iso = DateTimeFormat.ISO.DATE_TIME) LocalDateTime period) {
		LocalDateTime hour = period == null ? LocalDateTime.now().truncatedTo(ChronoUnit.HOURS) : period.truncatedTo(ChronoUnit.HOURS);
		Map<String, Object> view = new LinkedHashMap<>();
		view.put("period", hour.toString());
		view.put("domains", reportService.domains(hour));
		view.put("received", tcpMessageServer.received());
		view.put("lost", tcpMessageServer.lost());
		return ResponseUtils.success(view);
	}

	@GetMapping("/reports/transaction")
	@PreAuthorize("@ss.hasPermission('report:transaction:query')")
	public Response<Map<String, Object>> transaction(@RequestParam("domain") String domain, @RequestParam(value = "period", required = false) @DateTimeFormat(iso = DateTimeFormat.ISO.DATE_TIME) LocalDateTime period) {
		return ResponseUtils.success(reportService.query("transaction", domain, hour(period)));
	}

	@GetMapping("/reports/event")
	@PreAuthorize("@ss.hasPermission('report:event:query')")
	public Response<Map<String, Object>> event(@RequestParam("domain") String domain, @RequestParam(value = "period", required = false) @DateTimeFormat(iso = DateTimeFormat.ISO.DATE_TIME) LocalDateTime period) {
		return ResponseUtils.success(reportService.query("event", domain, hour(period)));
	}

	@GetMapping("/reports/problem")
	@PreAuthorize("@ss.hasPermission('report:problem:query')")
	public Response<Map<String, Object>> problem(@RequestParam("domain") String domain, @RequestParam(value = "period", required = false) @DateTimeFormat(iso = DateTimeFormat.ISO.DATE_TIME) LocalDateTime period) {
		return ResponseUtils.success(reportService.query("problem", domain, hour(period)));
	}

	@GetMapping("/reports/heartbeat")
	@PreAuthorize("@ss.hasPermission('report:heartbeat:query')")
	public Response<Map<String, Object>> heartbeat(@RequestParam("domain") String domain, @RequestParam(value = "period", required = false) @DateTimeFormat(iso = DateTimeFormat.ISO.DATE_TIME) LocalDateTime period) {
		return ResponseUtils.success(reportService.query("heartbeat", domain, hour(period)));
	}

	@GetMapping("/reports/business")
	@PreAuthorize("@ss.hasPermission('report:business:query')")
	public Response<Map<String, Object>> business(@RequestParam("domain") String domain, @RequestParam(value = "period", required = false) @DateTimeFormat(iso = DateTimeFormat.ISO.DATE_TIME) LocalDateTime period) {
		return ResponseUtils.success(reportService.query("business", domain, hour(period)));
	}

	private LocalDateTime hour(LocalDateTime period) {
		return period == null ? LocalDateTime.now() : period;
	}
}
