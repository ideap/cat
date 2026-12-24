package com.dianping.cat.server;

import org.mybatis.spring.annotation.MapperScan;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;
import org.springframework.scheduling.annotation.EnableScheduling;

@SpringBootApplication
@EnableScheduling
@MapperScan("com.dianping.cat.server")
public class CatServerApplication {
	public static void main(String[] args) {
		SpringApplication.run(CatServerApplication.class, args);
	}
}
