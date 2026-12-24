<%@ page contentType="text/html; charset=utf-8"%>
<div class="well sidebar-nav" >
         <ul class="nav nav-list">
           <li class='nav-header'>项目配置</li>
	       <li class="text-left" id="projectList"><a href="?op=projects">项目信息配置</a></li>
	       <li class="text-left" id="domainGroupConfigUpdate"><a href="?op=domainGroupConfigUpdate">机器分组配置</a></li>
           <li class='nav-header'>应用监控配置</li>
	       <li class="text-left" id="transactionRule"><a href="?op=transactionRule">Transaction告警</a></li>
	       <li class="text-left" id="exceptionConfigList"><a href="?op=exception">异常告警配置</a></li>
	       <li class="text-left" id="displayPolicy"><a href="?op=displayPolicy">心跳报表配置</a></li>
	       <li class="text-left" id="heartbeatRuleConfigList"><a href="?op=heartbeatRuleConfigList">心跳告警配置</a></li>
	       <li class="text-left" id="topylogyNodeConfigList"><a href="?op=topologyGraphNodeConfigList">应用阀值配置</a></li>
	       <li class="text-left" id="topylogyEdgeConfigList"><a href="?op=topologyGraphEdgeConfigList">应用依赖配置</a></li>
           <li class='nav-header'>监控告警配置</li>
	       <li class="text-left" id="storageGroupConfigUpdate"><a href="storageGroupConfigUpdate">数据库分组配置</a></li>
	       <li class="text-left" id="policy"><a href="?op=alertPolicy">告警策略配置</a></li>
	       <li class="text-left" id="alertDefaultReceivers"><a href="?op=alertDefaultReceivers">默认告警人配置</a></li>
	       <li class="text-left" id="routerConfigUpdate"><a href="?op=routerConfigUpdate">客户端路由配置</a></li>
         </ul>
</div>
