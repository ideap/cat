package com.dianping.cat.server.config;

import org.springframework.context.annotation.Configuration;
import org.springframework.web.servlet.config.annotation.CorsRegistry;
import org.springframework.web.servlet.config.annotation.ViewControllerRegistry;
import org.springframework.web.servlet.config.annotation.WebMvcConfigurer;

@Configuration
public class WebConfig implements WebMvcConfigurer {
	@Override
	public void addCorsMappings(CorsRegistry registry) {
		registry.addMapping("/**").allowedOrigins("*").allowedMethods("*");
	}

	@Override
	public void addViewControllers(ViewControllerRegistry registry) {
		registry.addViewController("/transaction").setViewName("forward:/index.html");
		registry.addViewController("/event").setViewName("forward:/index.html");
		registry.addViewController("/problem").setViewName("forward:/index.html");
		registry.addViewController("/heartbeat").setViewName("forward:/index.html");
		registry.addViewController("/logview").setViewName("forward:/index.html");
		registry.addViewController("/config").setViewName("forward:/index.html");
	}
}
